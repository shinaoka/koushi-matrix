use super::*;
use super::{
    activity::*, directory::*, e2ee::*, live_signals::*, navigation::*, profile::*, room::*,
    search::*, session::*, timeline::*, views::*,
};
use koushi_protocol::{
    AccountCommand, AccountKey, AppCommand, CoreCommand, CreateRoomOptions, CreateRoomParentSpace,
    CreateRoomVisibility, MediaDownloadSelection, PaginationDirection, RequestId, RoomCommand,
    SearchCommand, SearchScope, SyncCommand, TimelineCommand, TimelineKey,
};
use koushi_state::{ActivityMarkReadTarget, ActivityTab};
use koushi_state::{
    AuthSecret, ComposerDocument, DisplayPlatform, LoginRequest, PresenceKind,
    RoomHistoryVisibility, RoomJoinRule, RoomModerationAction, RoomSettingChange, RoomTagKind,
    ThreadOpenIntent,
};
pub(super) fn fake_request_id(sequence: u64) -> koushi_protocol::RequestId {
    koushi_protocol::RequestId {
        connection_id: koushi_protocol::RuntimeConnectionId(7),
        sequence,
    }
}

#[test]
fn tauri_command_routes_build_expected_core_commands() {
    let active_account_key = AccountKey("@alice:example.org".to_owned());
    let active_session_key = koushi_protocol::SessionKeyId {
        homeserver: "https://example.org".to_owned(),
        user_id: "@alice:example.org".to_owned(),
        device_id: "DEVICE".to_owned(),
    };
    let room_id = "!room:example.org".to_owned();
    let transaction_id = "desktop-1".to_owned();
    let body = "body with visible content".to_owned();
    let edit_body = "updated body".to_owned();
    let query = "search terms".to_owned();

    match build_submit_login_command(
        fake_request_id(1),
        LoginRequest {
            homeserver: "https://matrix.example.org".to_owned(),
            username: "alice".to_owned(),
            password: AuthSecret::new("password-123"),
            device_display_name: Some("Laptop".to_owned()),
        },
        DisplayPlatform::Linux,
    ) {
        CoreCommand::Account(AccountCommand::LoginPassword {
            request_id,
            request,
            platform,
        }) => {
            assert_eq!(request_id, fake_request_id(1));
            assert_eq!(request.homeserver, "https://matrix.example.org");
            assert_eq!(request.username, "alice");
            assert_eq!(request.password.expose_secret(), "password-123");
            assert_eq!(request.device_display_name.as_deref(), Some("Laptop"));
            assert_eq!(platform, DisplayPlatform::Linux);
        }
        other => panic!("unexpected command: {other:?}"),
    }

    match build_submit_soft_logout_reauth_command(
        fake_request_id(102),
        AuthSecret::new("reauth-password-123"),
    ) {
        CoreCommand::Account(AccountCommand::SoftLogoutReauth {
            request_id,
            password,
        }) => {
            assert_eq!(request_id, fake_request_id(102));
            assert_eq!(password.expose_secret(), "reauth-password-123");
        }
        other => panic!("unexpected command: {other:?}"),
    }

    match build_discover_login_command(
        fake_request_id(101),
        "https://matrix.example.org".to_owned(),
    ) {
        CoreCommand::Account(AccountCommand::DiscoverLogin {
            request_id,
            homeserver,
        }) => {
            assert_eq!(request_id, fake_request_id(101));
            assert_eq!(homeserver, "https://matrix.example.org");
        }
        other => panic!("unexpected command: {other:?}"),
    }

    match build_start_oidc_login_command(
        fake_request_id(103),
        "https://matrix.example.org".to_owned(),
        koushi_state::DelegatedAuthMethod::OAuth,
        Some("swarm:host-a:bot".to_owned()),
    ) {
        CoreCommand::Account(AccountCommand::StartOidcLogin {
            request_id,
            homeserver,
            method,
            redirect_uri,
            create_account,
            device_display_name,
        }) => {
            assert!(!create_account);
            assert_eq!(redirect_uri, crate::OIDC_REDIRECT_URI);
            assert_eq!(request_id, fake_request_id(103));
            assert_eq!(homeserver, "https://matrix.example.org");
            assert_eq!(method, koushi_state::DelegatedAuthMethod::OAuth);
            assert_eq!(device_display_name.as_deref(), Some("swarm:host-a:bot"));
        }
        other => panic!("unexpected command: {other:?}"),
    }

    match build_switch_account_command(fake_request_id(2), "@bob:example.org".to_owned()) {
        CoreCommand::Account(AccountCommand::SwitchAccount {
            request_id,
            account_key,
        }) => {
            assert_eq!(request_id, fake_request_id(2));
            assert_eq!(
                account_key,
                koushi_protocol::AccountKey("@bob:example.org".to_owned())
            );
        }
        other => panic!("unexpected command: {other:?}"),
    }

    match build_submit_recovery_command(fake_request_id(3), AuthSecret::new("recovery-123")) {
        CoreCommand::Account(AccountCommand::SubmitRecovery {
            request_id,
            request,
        }) => {
            assert_eq!(request_id, fake_request_id(3));
            assert_eq!(request.secret.expose_secret(), "recovery-123");
        }
        other => panic!("unexpected command: {other:?}"),
    }

    match build_export_room_keys_command(
        fake_request_id(33),
        AuthSecret::new("room-key-transfer-phrase"),
    ) {
        CoreCommand::Account(AccountCommand::ExportRoomKeys {
            request_id,
            request,
        }) => {
            assert_eq!(request_id, fake_request_id(33));
            assert_eq!(
                request.passphrase.expose_secret(),
                "room-key-transfer-phrase"
            );
        }
        other => panic!("unexpected command: {other:?}"),
    }

    match build_import_room_keys_command(
        fake_request_id(34),
        AuthSecret::new("room-key-transfer-phrase"),
    ) {
        CoreCommand::Account(AccountCommand::ImportRoomKeys {
            request_id,
            request,
        }) => {
            assert_eq!(request_id, fake_request_id(34));
            assert_eq!(
                request.passphrase.expose_secret(),
                "room-key-transfer-phrase"
            );
        }
        other => panic!("unexpected command: {other:?}"),
    }

    match build_bootstrap_secure_backup_command(
        fake_request_id(35),
        Some(AuthSecret::new("backup-setup-phrase")),
        koushi_state::SecureBackupSetupIntent::InitialSetup,
    ) {
        CoreCommand::Account(AccountCommand::BootstrapSecureBackup {
            request_id,
            request,
        }) => {
            assert_eq!(request_id, fake_request_id(35));
            assert_eq!(
                request
                    .passphrase
                    .as_ref()
                    .expect("passphrase")
                    .expose_secret(),
                "backup-setup-phrase"
            );
            // #927: setup reveals the key on screen; no destination.
            assert!(!request.recovery_key_destination_requested);
            assert_eq!(
                request.intent,
                koushi_state::SecureBackupSetupIntent::InitialSetup
            );
        }
        other => panic!("unexpected command: {other:?}"),
    }

    match build_change_secure_backup_passphrase_command(
        fake_request_id(36),
        AuthSecret::new("old-backup-phrase"),
        AuthSecret::new("new-backup-phrase"),
    ) {
        CoreCommand::Account(AccountCommand::ChangeSecureBackupPassphrase {
            request_id,
            request,
        }) => {
            assert_eq!(request_id, fake_request_id(36));
            assert_eq!(request.old_secret.expose_secret(), "old-backup-phrase");
            assert_eq!(request.new_passphrase.expose_secret(), "new-backup-phrase");
        }
        other => panic!("unexpected command: {other:?}"),
    }

    match build_save_secure_backup_recovery_key_command(fake_request_id(37), 35) {
        CoreCommand::Account(AccountCommand::SaveSecureBackupRecoveryKey {
            request_id,
            reveal_request_id,
        }) => {
            assert_eq!(request_id, fake_request_id(37));
            assert_eq!(reveal_request_id, 35);
        }
        other => panic!("unexpected command: {other:?}"),
    }

    match build_confirm_secure_backup_recovery_key_saved_command(fake_request_id(38), 35) {
        CoreCommand::Account(AccountCommand::ConfirmSecureBackupRecoveryKeySaved {
            request_id,
            reveal_request_id,
        }) => {
            assert_eq!(request_id, fake_request_id(38));
            assert_eq!(reveal_request_id, 35);
        }
        other => panic!("unexpected command: {other:?}"),
    }

    match build_logout_command(fake_request_id(4)) {
        CoreCommand::Account(AccountCommand::Logout { request_id }) => {
            assert_eq!(request_id, fake_request_id(4));
        }
        other => panic!("unexpected command: {other:?}"),
    }

    match build_retry_sliding_sync_capability_command(fake_request_id(41)) {
        CoreCommand::Account(AccountCommand::RetrySlidingSyncCapability { request_id }) => {
            assert_eq!(request_id, fake_request_id(41));
        }
        other => panic!("unexpected command: {other:?}"),
    }

    match build_change_homeserver_command(fake_request_id(42)) {
        CoreCommand::Account(AccountCommand::ChangeHomeserver { request_id }) => {
            assert_eq!(request_id, fake_request_id(42));
        }
        other => panic!("unexpected command: {other:?}"),
    }

    match build_restart_sync_command(fake_request_id(5)) {
        CoreCommand::Sync(SyncCommand::Restart { request_id }) => {
            assert_eq!(request_id, fake_request_id(5));
        }
        other => panic!("unexpected command: {other:?}"),
    }

    match build_select_space_command(fake_request_id(6), Some("!space:example.org".to_owned())) {
        CoreCommand::Room(RoomCommand::SelectSpace {
            request_id,
            space_id,
        }) => {
            assert_eq!(request_id, fake_request_id(6));
            assert_eq!(space_id.as_deref(), Some("!space:example.org"));
        }
        other => panic!("unexpected command: {other:?}"),
    }

    match build_reorder_spaces_command(
        fake_request_id(37),
        vec![
            "!space-b:example.org".to_owned(),
            "!space-a:example.org".to_owned(),
        ],
    ) {
        CoreCommand::Room(RoomCommand::ReorderSpaces {
            request_id,
            space_ids,
        }) => {
            assert_eq!(request_id, fake_request_id(37));
            assert_eq!(
                space_ids,
                vec!["!space-b:example.org", "!space-a:example.org"]
            );
        }
        other => panic!("unexpected command: {other:?}"),
    }

    match build_select_room_command(fake_request_id(7), room_id.clone()) {
        CoreCommand::Room(RoomCommand::SelectRoom {
            request_id,
            room_id: route_room_id,
        }) => {
            assert_eq!(request_id, fake_request_id(7));
            assert_eq!(route_room_id, room_id);
        }
        other => panic!("unexpected command: {other:?}"),
    }

    match build_paginate_timeline_backwards_command(
        fake_request_id(9),
        active_account_key.clone(),
        room_id.clone(),
    ) {
        CoreCommand::Timeline(TimelineCommand::Paginate {
            request_id,
            key,
            direction,
            event_count,
        }) => {
            assert_eq!(request_id, fake_request_id(9));
            assert_eq!(key.account_key, active_account_key);
            assert_eq!(
                key.kind,
                koushi_protocol::TimelineKind::Room {
                    room_id: room_id.clone()
                }
            );
            assert_eq!(direction, PaginationDirection::Backward);
            assert_eq!(event_count, 100);
        }
        other => panic!("unexpected command: {other:?}"),
    }

    match build_send_text_command(
        fake_request_id(11),
        active_account_key.clone(),
        room_id.clone(),
        transaction_id.clone(),
        ComposerDocument::from_plain_text(body.clone()),
    )
    .expect("send_text should build a command")
    {
        CoreCommand::Timeline(TimelineCommand::SendText {
            request_id,
            key,
            transaction_id: route_transaction_id,
            document,
        }) => {
            assert_eq!(request_id, fake_request_id(11));
            assert_eq!(key.account_key, active_account_key);
            assert_eq!(
                key.kind,
                koushi_protocol::TimelineKind::Room {
                    room_id: room_id.clone()
                }
            );
            assert_eq!(route_transaction_id, transaction_id);
            assert_eq!(document.plain_body(), body);
        }
        other => panic!("unexpected command: {other:?}"),
    }

    let scheduled_mention_doc = ComposerDocument::new(vec![
        koushi_state::ComposerInline::Text {
            text: "send later ".to_owned(),
        },
        koushi_state::ComposerInline::Mention {
            target: koushi_state::MentionTarget::User {
                user_id: "@member1:example.invalid".to_owned(),
                display_label: "Member One".to_owned(),
            },
            display_label: "Member One".to_owned(),
        },
    ]);
    match build_schedule_send_command(
        fake_request_id(33),
        active_session_key.clone(),
        koushi_state::ComposerTarget::Main {
            room_id: room_id.clone(),
        },
        scheduled_mention_doc.clone(),
        1_900_000_000_000,
        7.into(),
    )
    .expect("schedule_send should build a command")
    {
        CoreCommand::App(AppCommand::ScheduleSend {
            request_id,
            expected_account,
            room_id: route_room_id,
            thread_root_event_id,
            document,
            send_at_ms,
            draft_revision,
        }) => {
            assert_eq!(request_id, fake_request_id(33));
            assert_eq!(expected_account, active_session_key);
            assert_eq!(route_room_id, room_id);
            assert_eq!(thread_root_event_id, None);
            assert_eq!(document, scheduled_mention_doc);
            assert_eq!(send_at_ms, 1_900_000_000_000);
            assert_eq!(draft_revision, 7.into());
        }
        other => panic!("unexpected command: {other:?}"),
    }

    match build_schedule_send_command(
        fake_request_id(330),
        active_session_key.clone(),
        koushi_state::ComposerTarget::Thread {
            room_id: room_id.clone(),
            root_event_id: "$thread-root:example.test".to_owned(),
        },
        scheduled_mention_doc.clone(),
        1_900_000_010_000,
        8.into(),
    )
    .expect("thread schedule_send should build a command")
    {
        CoreCommand::App(AppCommand::ScheduleSend {
            room_id: route_room_id,
            thread_root_event_id,
            document,
            ..
        }) => {
            assert_eq!(route_room_id, room_id);
            assert_eq!(
                thread_root_event_id.as_deref(),
                Some("$thread-root:example.test")
            );
            assert_eq!(document, scheduled_mention_doc);
        }
        other => panic!("unexpected command: {other:?}"),
    }

    match build_cancel_scheduled_send_command(fake_request_id(34), "scheduled-1".to_owned())
        .expect("cancel_scheduled_send should build a command")
    {
        CoreCommand::App(AppCommand::CancelScheduledSend {
            request_id,
            scheduled_id,
        }) => {
            assert_eq!(request_id, fake_request_id(34));
            assert_eq!(scheduled_id, "scheduled-1");
        }
        other => panic!("unexpected command: {other:?}"),
    }

    match build_reschedule_scheduled_send_command(
        fake_request_id(35),
        "scheduled-1".to_owned(),
        scheduled_mention_doc.clone(),
        1_900_000_060_000,
    )
    .expect("reschedule_scheduled_send should build a command")
    {
        CoreCommand::App(AppCommand::RescheduleScheduledSend {
            request_id,
            scheduled_id,
            document,
            send_at_ms,
        }) => {
            assert_eq!(request_id, fake_request_id(35));
            assert_eq!(scheduled_id, "scheduled-1");
            assert_eq!(document, scheduled_mention_doc);
            assert_eq!(send_at_ms, 1_900_000_060_000);
        }
        other => panic!("unexpected command: {other:?}"),
    }

    match build_retry_send_command(
        fake_request_id(31),
        active_account_key.clone(),
        room_id.clone(),
        "sdk-txn-1".to_owned(),
    )
    .expect("retry_send should build a command")
    {
        CoreCommand::Timeline(TimelineCommand::RetrySend {
            request_id,
            key,
            transaction_id,
        }) => {
            assert_eq!(request_id, fake_request_id(31));
            assert_eq!(key.account_key, active_account_key);
            assert_eq!(
                key.kind,
                koushi_protocol::TimelineKind::Room {
                    room_id: room_id.clone()
                }
            );
            assert_eq!(transaction_id, "sdk-txn-1");
        }
        other => panic!("unexpected command: {other:?}"),
    }

    match build_cancel_send_command(
        fake_request_id(32),
        active_account_key.clone(),
        room_id.clone(),
        "sdk-txn-2".to_owned(),
    )
    .expect("cancel_send should build a command")
    {
        CoreCommand::Timeline(TimelineCommand::CancelSend {
            request_id,
            key,
            transaction_id,
        }) => {
            assert_eq!(request_id, fake_request_id(32));
            assert_eq!(key.account_key, active_account_key);
            assert_eq!(
                key.kind,
                koushi_protocol::TimelineKind::Room {
                    room_id: room_id.clone()
                }
            );
            assert_eq!(transaction_id, "sdk-txn-2");
        }
        other => panic!("unexpected command: {other:?}"),
    }

    match build_forward_message_command(
        fake_request_id(33),
        active_account_key.clone(),
        room_id.clone(),
        "$source-event".to_owned(),
        "!destination:example.invalid".to_owned(),
        "desktop-forward-1".to_owned(),
    )
    .expect("forward_message should build a command")
    {
        CoreCommand::Timeline(TimelineCommand::ForwardMessage {
            request_id,
            key,
            source_event_id,
            destination_room_id,
            transaction_id,
        }) => {
            assert_eq!(request_id, fake_request_id(33));
            assert_eq!(key.account_key, active_account_key);
            assert_eq!(
                key.kind,
                koushi_protocol::TimelineKind::Room {
                    room_id: room_id.clone()
                }
            );
            assert_eq!(source_event_id, "$source-event");
            assert_eq!(destination_room_id, "!destination:example.invalid");
            assert_eq!(transaction_id, "desktop-forward-1");
        }
        other => panic!("unexpected command: {other:?}"),
    }

    match build_load_message_source_command(
        fake_request_id(34),
        active_account_key.clone(),
        room_id.clone(),
        "$source-event".to_owned(),
    )
    .expect("load_message_source should build a command")
    {
        CoreCommand::Timeline(TimelineCommand::LoadMessageSource {
            request_id,
            key,
            event_id,
        }) => {
            assert_eq!(request_id, fake_request_id(34));
            assert_eq!(key.account_key, active_account_key);
            assert_eq!(
                key.kind,
                koushi_protocol::TimelineKind::Room {
                    room_id: room_id.clone()
                }
            );
            assert_eq!(event_id, "$source-event");
        }
        other => panic!("unexpected command: {other:?}"),
    }

    match build_request_room_key_command(
        fake_request_id(36),
        active_account_key.clone(),
        room_id.clone(),
        "$source-event".to_owned(),
        koushi_protocol::KeyRequestOrigin::User,
        Some(TimelineKey {
            account_key: AccountKey("@stale:example.invalid".to_owned()),
            kind: koushi_protocol::TimelineKind::Thread {
                room_id: room_id.clone(),
                root_event_id: "$thread-root".to_owned(),
            },
        }),
    )
    .expect("request_room_key should build a command")
    {
        CoreCommand::Timeline(TimelineCommand::RequestRoomKey {
            request_id,
            key,
            event_id,
            origin,
        }) => {
            assert_eq!(request_id, fake_request_id(36));
            assert_eq!(key.account_key, active_account_key);
            assert_eq!(
                key.kind,
                koushi_protocol::TimelineKind::Thread {
                    room_id: room_id.clone(),
                    root_event_id: "$thread-root".to_owned()
                }
            );
            assert_eq!(event_id, "$source-event");
            assert_eq!(origin, koushi_protocol::KeyRequestOrigin::User);
        }
        other => panic!("unexpected command: {other:?}"),
    }

    match build_request_late_decryption_command(
        fake_request_id(37),
        active_account_key.clone(),
        room_id.clone(),
        None,
    )
    .expect("request_late_decryption should build a command")
    {
        CoreCommand::Timeline(TimelineCommand::RequestLateDecryption { request_id, key }) => {
            assert_eq!(request_id, fake_request_id(37));
            assert_eq!(key.account_key, active_account_key);
            assert_eq!(
                key.kind,
                koushi_protocol::TimelineKind::Room {
                    room_id: room_id.clone()
                }
            );
        }
        other => panic!("unexpected command: {other:?}"),
    }

    assert!(
        build_retry_send_command(
            fake_request_id(35),
            active_account_key.clone(),
            room_id.clone(),
            " \t".to_owned()
        )
        .is_none()
    );
    assert!(
        build_cancel_send_command(
            fake_request_id(36),
            active_account_key.clone(),
            room_id.clone(),
            "\n".to_owned()
        )
        .is_none()
    );

    match build_download_media_command(
        fake_request_id(27),
        active_account_key.clone(),
        room_id.clone(),
        "$media-event".to_owned(),
        None,
    )
    .expect("download_media should build a command")
    {
        CoreCommand::Timeline(TimelineCommand::DownloadMedia {
            request_id,
            key,
            event_id,
            selection,
        }) => {
            assert_eq!(request_id, fake_request_id(27));
            assert_eq!(key.account_key, active_account_key);
            assert_eq!(
                key.kind,
                koushi_protocol::TimelineKind::Room {
                    room_id: room_id.clone()
                }
            );
            assert_eq!(event_id, "$media-event");
            assert_eq!(selection, MediaDownloadSelection::File);
        }
        other => panic!("unexpected command: {other:?}"),
    }

    match build_edit_message_command(
        fake_request_id(11),
        active_account_key.clone(),
        room_id.clone(),
        "$event".to_owned(),
        ComposerDocument::from_plain_text(edit_body.clone()),
    )
    .expect("edit_message should build a command")
    {
        CoreCommand::Timeline(TimelineCommand::EditText {
            request_id,
            key,
            event_id,
            document,
        }) => {
            assert_eq!(request_id, fake_request_id(11));
            assert_eq!(key.account_key, active_account_key);
            assert_eq!(
                key.kind,
                koushi_protocol::TimelineKind::Room {
                    room_id: room_id.clone()
                }
            );
            assert_eq!(event_id, "$event");
            assert_eq!(document.plain_body(), edit_body);
        }
        other => panic!("unexpected command: {other:?}"),
    }

    match build_redact_message_command(
        fake_request_id(12),
        active_account_key.clone(),
        room_id.clone(),
        "$event".to_owned(),
    ) {
        CoreCommand::Timeline(TimelineCommand::Redact {
            request_id,
            key,
            event_id,
        }) => {
            assert_eq!(request_id, fake_request_id(12));
            assert_eq!(key.account_key, active_account_key);
            assert_eq!(
                key.kind,
                koushi_protocol::TimelineKind::Room {
                    room_id: room_id.clone()
                }
            );
            assert_eq!(event_id, "$event");
        }
        other => panic!("unexpected command: {other:?}"),
    }

    match build_send_reaction_command(
        fake_request_id(25),
        active_account_key.clone(),
        room_id.clone(),
        "$event".to_owned(),
        "👍".to_owned(),
    )
    .expect("send_reaction should build a command")
    {
        CoreCommand::Timeline(TimelineCommand::SendReaction {
            request_id,
            key,
            event_id,
            reaction_key,
        }) => {
            assert_eq!(request_id, fake_request_id(25));
            assert_eq!(key.account_key, active_account_key);
            assert_eq!(
                key.kind,
                koushi_protocol::TimelineKind::Room {
                    room_id: room_id.clone()
                }
            );
            assert_eq!(event_id, "$event");
            assert_eq!(reaction_key, "👍");
        }
        other => panic!("unexpected command: {other:?}"),
    }

    match super::timeline::build_start_poll_command(
        fake_request_id(251),
        active_account_key.clone(),
        room_id.clone(),
        "Synthetic tea?".to_owned(),
        vec!["Sencha".to_owned(), "Hojicha".to_owned()],
        koushi_state::PollKind::Undisclosed,
        1,
    )
    .expect("start_poll should build a command")
    {
        CoreCommand::Timeline(TimelineCommand::StartPoll {
            request_id,
            key,
            question,
            options,
            kind,
            max_selections,
        }) => {
            assert_eq!(request_id, fake_request_id(251));
            assert_eq!(key.account_key, active_account_key);
            assert_eq!(question, "Synthetic tea?");
            assert_eq!(options, vec!["Sencha", "Hojicha"]);
            assert_eq!(kind, koushi_state::PollKind::Undisclosed);
            assert_eq!(max_selections, 1);
        }
        other => panic!("unexpected command: {other:?}"),
    }

    match super::timeline::build_cast_poll_vote_command(
        fake_request_id(252),
        active_account_key.clone(),
        room_id.clone(),
        "$poll".to_owned(),
        "opt-1".to_owned(),
    )
    .expect("cast_poll_vote should build a command")
    {
        CoreCommand::Timeline(TimelineCommand::TogglePollOption {
            request_id,
            poll_event_id,
            option_id,
            ..
        }) => {
            assert_eq!(request_id, fake_request_id(252));
            assert_eq!(poll_event_id, "$poll");
            assert_eq!(option_id, "opt-1");
        }
        other => panic!("unexpected command: {other:?}"),
    }

    match super::timeline::build_end_poll_command(
        fake_request_id(253),
        active_account_key.clone(),
        room_id.clone(),
        "$poll".to_owned(),
    )
    .expect("end_poll should build a command")
    {
        CoreCommand::Timeline(TimelineCommand::EndPoll {
            request_id,
            poll_event_id,
            ..
        }) => {
            assert_eq!(request_id, fake_request_id(253));
            assert_eq!(poll_event_id, "$poll");
        }
        other => panic!("unexpected command: {other:?}"),
    }

    match build_redact_reaction_command(
        fake_request_id(26),
        active_account_key.clone(),
        room_id.clone(),
        "$event".to_owned(),
        "👍".to_owned(),
        "$reaction".to_owned(),
    )
    .expect("redact_reaction should build a command")
    {
        CoreCommand::Timeline(TimelineCommand::RedactReaction {
            request_id,
            key,
            event_id,
            reaction_key,
            reaction_event_id,
        }) => {
            assert_eq!(request_id, fake_request_id(26));
            assert_eq!(key.account_key, active_account_key);
            assert_eq!(
                key.kind,
                koushi_protocol::TimelineKind::Room {
                    room_id: room_id.clone()
                }
            );
            assert_eq!(event_id, "$event");
            assert_eq!(reaction_key, "👍");
            assert_eq!(reaction_event_id, "$reaction");
        }
        other => panic!("unexpected command: {other:?}"),
    }

    match build_send_read_receipt_command(
        fake_request_id(28),
        active_account_key.clone(),
        room_id.clone(),
        "$receipt-event".to_owned(),
        None,
    )
    .expect("send_read_receipt should build a command")
    {
        CoreCommand::Timeline(TimelineCommand::SendReadReceipt {
            request_id,
            key,
            event_id,
        }) => {
            assert_eq!(request_id, fake_request_id(28));
            assert_eq!(key.account_key, active_account_key);
            assert_eq!(
                key.kind,
                koushi_protocol::TimelineKind::Room {
                    room_id: room_id.clone()
                }
            );
            assert_eq!(event_id, "$receipt-event");
        }
        other => panic!("unexpected command: {other:?}"),
    }

    match build_send_read_receipt_command(
        fake_request_id(128),
        active_account_key.clone(),
        room_id.clone(),
        "$thread-receipt-event".to_owned(),
        Some("$thread-root".to_owned()),
    )
    .expect("thread send_read_receipt should build a command")
    {
        CoreCommand::Timeline(TimelineCommand::SendReadReceipt {
            request_id,
            key,
            event_id,
        }) => {
            assert_eq!(request_id, fake_request_id(128));
            assert_eq!(key.account_key, active_account_key);
            assert_eq!(
                key.kind,
                koushi_protocol::TimelineKind::Thread {
                    room_id: room_id.clone(),
                    root_event_id: "$thread-root".to_owned()
                }
            );
            assert_eq!(event_id, "$thread-receipt-event");
        }
        other => panic!("unexpected command: {other:?}"),
    }

    match build_set_fully_read_command(
        fake_request_id(29),
        active_account_key.clone(),
        room_id.clone(),
        "$fully-read-event".to_owned(),
    )
    .expect("set_fully_read should build a command")
    {
        CoreCommand::Timeline(TimelineCommand::SetFullyRead {
            request_id,
            key,
            event_id,
        }) => {
            assert_eq!(request_id, fake_request_id(29));
            assert_eq!(key.account_key, active_account_key);
            assert_eq!(
                key.kind,
                koushi_protocol::TimelineKind::Room {
                    room_id: room_id.clone()
                }
            );
            assert_eq!(event_id, "$fully-read-event");
        }
        other => panic!("unexpected command: {other:?}"),
    }

    match build_observe_timeline_viewport_command(
        fake_request_id(31),
        active_account_key.clone(),
        room_id.clone(),
        Some("$first-visible".to_owned()),
        Some("$last-visible".to_owned()),
        Vec::new(),
        false,
        TimelineBottomArrival::User,
        None,
        None,
        Vec::new(),
        None,
        None,
    ) {
        CoreCommand::Timeline(TimelineCommand::ObserveViewport {
            request_id,
            key,
            observation,
        }) => {
            assert_eq!(request_id, fake_request_id(31));
            assert_eq!(key.account_key, active_account_key);
            assert_eq!(
                key.kind,
                koushi_protocol::TimelineKind::Room {
                    room_id: room_id.clone()
                }
            );
            assert_eq!(
                observation.first_visible_event_id.as_deref(),
                Some("$first-visible")
            );
            assert_eq!(
                observation.last_visible_event_id.as_deref(),
                Some("$last-visible")
            );
            assert!(observation.visible_gap_ids.is_empty());
            assert!(!observation.at_bottom);
        }
        other => panic!("unexpected command: {other:?}"),
    }

    match build_open_timeline_at_timestamp_command(
        fake_request_id(32),
        room_id.clone(),
        1_718_000_000_000,
    ) {
        CoreCommand::App(AppCommand::OpenTimelineAtTimestamp {
            request_id,
            room_id: command_room_id,
            timestamp_ms,
        }) => {
            assert_eq!(request_id, fake_request_id(32));
            assert_eq!(command_room_id, room_id);
            assert_eq!(timestamp_ms, 1_718_000_000_000);
        }
        other => panic!("unexpected command: {other:?}"),
    }

    match build_set_typing_command(
        fake_request_id(30),
        active_account_key.clone(),
        room_id.clone(),
        true,
    ) {
        CoreCommand::Timeline(TimelineCommand::SetTyping {
            request_id,
            key,
            is_typing,
        }) => {
            assert_eq!(request_id, fake_request_id(30));
            assert_eq!(key.account_key, active_account_key);
            assert_eq!(
                key.kind,
                koushi_protocol::TimelineKind::Room {
                    room_id: room_id.clone()
                }
            );
            assert!(is_typing);
        }
        other => panic!("unexpected command: {other:?}"),
    }

    match build_set_presence_command(fake_request_id(31), PresenceKind::Away) {
        CoreCommand::Account(AccountCommand::SetPresence {
            request_id,
            presence,
        }) => {
            assert_eq!(request_id, fake_request_id(31));
            assert_eq!(presence, PresenceKind::Away);
        }
        other => panic!("unexpected command: {other:?}"),
    }

    match build_set_display_name_command(fake_request_id(32), Some("Private Display".to_owned())) {
        CoreCommand::Account(AccountCommand::SetDisplayName {
            request_id,
            display_name,
        }) => {
            assert_eq!(request_id, fake_request_id(32));
            assert_eq!(display_name.as_deref(), Some("Private Display"));
            let debug = format!(
                "{:?}",
                CoreCommand::Account(AccountCommand::SetDisplayName {
                    request_id,
                    display_name,
                })
            );
            assert!(!debug.contains("Private Display"), "{debug}");
        }
        other => panic!("unexpected command: {other:?}"),
    }

    match build_set_local_user_alias_command(
        fake_request_id(34),
        "@target:example.invalid".to_owned(),
        Some("Desk Alias".to_owned()),
    ) {
        CoreCommand::Account(AccountCommand::SetLocalUserAlias {
            request_id,
            user_id,
            alias,
        }) => {
            assert_eq!(request_id, fake_request_id(34));
            assert_eq!(user_id, "@target:example.invalid");
            assert_eq!(alias.as_deref(), Some("Desk Alias"));
            let debug = format!(
                "{:?}",
                CoreCommand::Account(AccountCommand::SetLocalUserAlias {
                    request_id,
                    user_id,
                    alias,
                })
            );
            assert!(!debug.contains("@target:example.invalid"), "{debug}");
            assert!(!debug.contains("Desk Alias"), "{debug}");
        }
        other => panic!("unexpected command: {other:?}"),
    }

    match build_set_local_user_alias_command(
        fake_request_id(35),
        "@target:example.invalid".to_owned(),
        None,
    ) {
        CoreCommand::Account(AccountCommand::SetLocalUserAlias {
            request_id,
            user_id,
            alias,
        }) => {
            assert_eq!(request_id, fake_request_id(35));
            assert_eq!(user_id, "@target:example.invalid");
            assert_eq!(alias, None);
        }
        other => panic!("unexpected command: {other:?}"),
    }

    match build_ignore_user_command(fake_request_id(60), "@ignored:example.invalid".to_owned()) {
        CoreCommand::Account(AccountCommand::IgnoreUser {
            request_id,
            user_id,
        }) => {
            assert_eq!(request_id, fake_request_id(60));
            assert_eq!(user_id, "@ignored:example.invalid");
            let debug = format!(
                "{:?}",
                CoreCommand::Account(AccountCommand::IgnoreUser {
                    request_id,
                    user_id
                })
            );
            assert!(!debug.contains("@ignored:example.invalid"), "{debug}");
        }
        other => panic!("unexpected command: {other:?}"),
    }

    match build_unignore_user_command(fake_request_id(61), "@ignored:example.invalid".to_owned()) {
        CoreCommand::Account(AccountCommand::UnignoreUser {
            request_id,
            user_id,
        }) => {
            assert_eq!(request_id, fake_request_id(61));
            assert_eq!(user_id, "@ignored:example.invalid");
            let debug = format!(
                "{:?}",
                CoreCommand::Account(AccountCommand::UnignoreUser {
                    request_id,
                    user_id
                })
            );
            assert!(!debug.contains("@ignored:example.invalid"), "{debug}");
        }
        other => panic!("unexpected command: {other:?}"),
    }

    match build_report_user_command(
        fake_request_id(62),
        "@reported:example.invalid".to_owned(),
        Some("spam".to_owned()),
    ) {
        CoreCommand::Account(AccountCommand::ReportUser {
            request_id,
            user_id,
            reason,
        }) => {
            assert_eq!(request_id, fake_request_id(62));
            assert_eq!(user_id, "@reported:example.invalid");
            assert_eq!(reason, "spam");
            let debug = format!(
                "{:?}",
                CoreCommand::Account(AccountCommand::ReportUser {
                    request_id,
                    user_id,
                    reason: reason.clone(),
                })
            );
            assert!(!debug.contains("@reported:example.invalid"), "{debug}");
            assert!(!debug.contains("spam"), "{debug}");
        }
        other => panic!("unexpected command: {other:?}"),
    }

    match build_report_content_command(
        fake_request_id(63),
        room_id.clone(),
        "$reported-event".to_owned(),
        Some("abuse".to_owned()),
    ) {
        CoreCommand::Room(RoomCommand::ReportContent {
            request_id,
            room_id: route_room_id,
            event_id,
            reason,
        }) => {
            assert_eq!(request_id, fake_request_id(63));
            assert_eq!(route_room_id, room_id);
            assert_eq!(event_id, "$reported-event");
            assert_eq!(reason.as_deref(), Some("abuse"));
            let debug = format!(
                "{:?}",
                CoreCommand::Room(RoomCommand::ReportContent {
                    request_id,
                    room_id: route_room_id.clone(),
                    event_id: event_id.clone(),
                    reason: reason.clone(),
                })
            );
            assert!(!debug.contains("$reported-event"), "{debug}");
            assert!(!debug.contains("abuse"), "{debug}");
        }
        other => panic!("unexpected command: {other:?}"),
    }

    match build_report_room_command(
        fake_request_id(64),
        room_id.clone(),
        Some("spam room".to_owned()),
    ) {
        CoreCommand::Room(RoomCommand::ReportRoom {
            request_id,
            room_id: route_room_id,
            reason,
        }) => {
            assert_eq!(request_id, fake_request_id(64));
            assert_eq!(route_room_id, room_id);
            assert_eq!(reason, "spam room");
            let debug = format!(
                "{:?}",
                CoreCommand::Room(RoomCommand::ReportRoom {
                    request_id,
                    room_id: route_room_id.clone(),
                    reason: reason.clone(),
                })
            );
            assert!(!debug.contains("spam room"), "{debug}");
        }
        other => panic!("unexpected command: {other:?}"),
    }

    match build_set_avatar_command(
        fake_request_id(33),
        "image/png".to_owned(),
        vec![9, 8, 7, 6],
    ) {
        CoreCommand::Account(AccountCommand::SetAvatar {
            request_id,
            request,
        }) => {
            assert_eq!(request_id, fake_request_id(33));
            assert_eq!(request.mime_type, "image/png");
            assert_eq!(request.bytes, vec![9, 8, 7, 6]);
            let debug = format!(
                "{:?}",
                CoreCommand::Account(AccountCommand::SetAvatar {
                    request_id,
                    request,
                })
            );
            assert!(debug.contains("image/png"), "{debug}");
            assert!(!debug.contains("9, 8, 7, 6"), "{debug}");
        }
        other => panic!("unexpected command: {other:?}"),
    }

    match build_leave_room_command(fake_request_id(13), room_id.clone()) {
        CoreCommand::Room(RoomCommand::LeaveRoom {
            request_id,
            room_id: route_room_id,
        }) => {
            assert_eq!(request_id, fake_request_id(13));
            assert_eq!(route_room_id, room_id);
        }
        other => panic!("unexpected command: {other:?}"),
    }

    let child_room_ids = vec!["!child:example.invalid".to_owned()];
    match build_leave_space_command(
        fake_request_id(13),
        "!space:example.invalid".to_owned(),
        child_room_ids.clone(),
    ) {
        CoreCommand::Room(RoomCommand::LeaveSpace {
            request_id,
            space_id,
            child_room_ids: route_child_room_ids,
        }) => {
            assert_eq!(request_id, fake_request_id(13));
            assert_eq!(space_id, "!space:example.invalid");
            assert_eq!(route_child_room_ids, child_room_ids);
        }
        other => panic!("unexpected command: {other:?}"),
    }

    match build_forget_room_command(fake_request_id(14), room_id.clone()) {
        CoreCommand::Room(RoomCommand::ForgetRoom {
            request_id,
            room_id: route_room_id,
        }) => {
            assert_eq!(request_id, fake_request_id(14));
            assert_eq!(route_room_id, room_id);
        }
        other => panic!("unexpected command: {other:?}"),
    }

    match build_submit_search_command(
        fake_request_id(15),
        query.clone(),
        resolve_search_scope_from_active_room(
            SearchScopeKind::CurrentRoom,
            Some(room_id.clone()),
            Some("!space:example.org".to_owned()),
        ),
    ) {
        CoreCommand::Search(SearchCommand::Query {
            request_id,
            query: route_query,
            scope,
            ..
        }) => {
            assert_eq!(request_id, fake_request_id(15));
            assert_eq!(route_query, query);
            assert_eq!(
                scope,
                SearchScope::CurrentRoom {
                    room_id: room_id.clone()
                }
            );
        }
        other => panic!("unexpected command: {other:?}"),
    }

    assert_eq!(
        resolve_search_scope_from_active_room(SearchScopeKind::CurrentRoom, None, None),
        SearchScope::CurrentRoom {
            room_id: String::new()
        }
    );
    assert_eq!(
        resolve_search_scope_from_active_room(
            SearchScopeKind::CurrentSpace,
            Some(room_id.clone()),
            Some("!space:example.org".to_owned()),
        ),
        SearchScope::CurrentSpace {
            space_id: "!space:example.org".to_owned()
        }
    );
    match build_dismiss_unverified_own_sessions_alert_command(fake_request_id(161)) {
        CoreCommand::App(AppCommand::DismissUnverifiedOwnSessionsAlert { request_id }) => {
            assert_eq!(request_id, fake_request_id(161));
        }
        other => panic!("unexpected command: {other:?}"),
    }
    match build_dismiss_event_navigation_failure_command(fake_request_id(160)) {
        CoreCommand::App(AppCommand::DismissEventNavigationFailure { request_id }) => {
            assert_eq!(request_id, fake_request_id(160));
        }
        other => panic!("unexpected command: {other:?}"),
    }

    match build_close_search_command(fake_request_id(16)) {
        CoreCommand::App(AppCommand::CloseSearch { request_id }) => {
            assert_eq!(request_id, fake_request_id(16));
        }
        other => panic!("unexpected command: {other:?}"),
    }

    match build_create_room_command(
        fake_request_id(17),
        CreateRoomOptions {
            name: "Local QA Room".to_owned(),
            topic: Some("Local topic".to_owned()),
            alias_localpart: Some("local-qa-room".to_owned()),
            encrypted: false,
            invited_only: false,
            visibility: CreateRoomVisibility::Public,
            parent_space: Some(CreateRoomParentSpace {
                space_id: "!space:example.org".to_owned(),
            }),
            access_policy: Some(koushi_state::RoomAccessPolicy::new(
                RoomJoinRule::Invite,
                Vec::new(),
            )),
            history: Some(RoomHistoryVisibility::Joined),
        },
    ) {
        CoreCommand::Room(RoomCommand::CreateRoom {
            request_id,
            options,
        }) => {
            assert_eq!(request_id, fake_request_id(17));
            assert_eq!(options.name, "Local QA Room");
            assert_eq!(options.topic.as_deref(), Some("Local topic"));
            assert_eq!(options.alias_localpart.as_deref(), Some("local-qa-room"));
            assert!(!options.encrypted);
            assert_eq!(options.visibility, CreateRoomVisibility::Public);
            assert_eq!(
                options
                    .parent_space
                    .as_ref()
                    .map(|parent| parent.space_id.as_str()),
                Some("!space:example.org")
            );
            assert_eq!(
                options.access_policy,
                Some(koushi_state::RoomAccessPolicy::new(
                    RoomJoinRule::Invite,
                    Vec::new(),
                ))
            );
            assert_eq!(options.history, Some(RoomHistoryVisibility::Joined));
        }
        other => panic!("unexpected command: {other:?}"),
    }

    match build_create_space_command(fake_request_id(17), "Local QA Space".to_owned()) {
        CoreCommand::Room(RoomCommand::CreateSpace { request_id, name }) => {
            assert_eq!(request_id, fake_request_id(17));
            assert_eq!(name, "Local QA Space");
        }
        other => panic!("unexpected command: {other:?}"),
    }

    match build_set_space_child_command(
        fake_request_id(18),
        "!space:example.org".to_owned(),
        "!room:example.org".to_owned(),
    ) {
        CoreCommand::Room(RoomCommand::SetSpaceChild {
            request_id,
            space_id,
            child_room_id,
        }) => {
            assert_eq!(request_id, fake_request_id(18));
            assert_eq!(space_id, "!space:example.org");
            assert_eq!(child_room_id, "!room:example.org");
        }
        other => panic!("unexpected command: {other:?}"),
    }

    match build_set_space_child_suggested_command(
        fake_request_id(18),
        "!space:example.org".to_owned(),
        "!room:example.org".to_owned(),
        true,
    ) {
        CoreCommand::Room(RoomCommand::SetSpaceChildSuggested {
            request_id,
            space_id,
            child_room_id,
            suggested,
        }) => {
            assert_eq!(request_id, fake_request_id(18));
            assert_eq!(space_id, "!space:example.org");
            assert_eq!(child_room_id, "!room:example.org");
            assert!(suggested);
        }
        other => panic!("unexpected command: {other:?}"),
    }

    // #1410: the GUI never names the rooms to join; Core uses its offer.
    match build_join_suggested_space_rooms_command(
        fake_request_id(18),
        "!space:example.org".to_owned(),
    ) {
        CoreCommand::Room(RoomCommand::JoinSuggestedSpaceRooms {
            request_id,
            space_id,
            room_ids,
        }) => {
            assert_eq!(request_id, fake_request_id(18));
            assert_eq!(space_id, "!space:example.org");
            assert!(room_ids.is_empty());
        }
        other => panic!("unexpected command: {other:?}"),
    }

    match build_dismiss_suggested_space_rooms_command(
        fake_request_id(18),
        "!space:example.org".to_owned(),
    ) {
        CoreCommand::Room(RoomCommand::DismissSuggestedSpaceRooms {
            request_id,
            space_id,
        }) => {
            assert_eq!(request_id, fake_request_id(18));
            assert_eq!(space_id, "!space:example.org");
        }
        other => panic!("unexpected command: {other:?}"),
    }

    match build_accept_invite_command(fake_request_id(19), "!invite:example.org".to_owned()) {
        CoreCommand::Room(RoomCommand::AcceptInvite {
            request_id,
            room_id,
        }) => {
            assert_eq!(request_id, fake_request_id(19));
            assert_eq!(room_id, "!invite:example.org");
        }
        other => panic!("unexpected command: {other:?}"),
    }

    match build_decline_invite_command(fake_request_id(20), "!decline:example.org".to_owned()) {
        CoreCommand::Room(RoomCommand::DeclineInvite {
            request_id,
            room_id,
        }) => {
            assert_eq!(request_id, fake_request_id(20));
            assert_eq!(room_id, "!decline:example.org");
        }
        other => panic!("unexpected command: {other:?}"),
    }

    for missing in [
        koushi_protocol::command::DirectMessageMissingPolicy::Create,
        koushi_protocol::command::DirectMessageMissingPolicy::Report,
    ] {
        match build_start_direct_message_command(
            fake_request_id(21),
            "@target:example.org".to_owned(),
            missing,
        ) {
            CoreCommand::Room(RoomCommand::StartDirectMessage {
                request_id,
                user_id,
                missing: built,
            }) => {
                assert_eq!(request_id, fake_request_id(21));
                assert_eq!(user_id, "@target:example.org");
                assert_eq!(built, missing);
            }
            other => panic!("unexpected command: {other:?}"),
        }
    }

    match build_invite_user_command(
        fake_request_id(22),
        "!room:example.org".to_owned(),
        "@target:example.org".to_owned(),
    ) {
        CoreCommand::Room(RoomCommand::InviteUser {
            request_id,
            room_id,
            user_id,
        }) => {
            assert_eq!(request_id, fake_request_id(22));
            assert_eq!(room_id, "!room:example.org");
            assert_eq!(user_id, "@target:example.org");
        }
        other => panic!("unexpected command: {other:?}"),
    }

    match build_set_room_tag_command(
        fake_request_id(23),
        "!room:example.org".to_owned(),
        RoomTagKind::Favourite,
        Some(0.25),
    ) {
        CoreCommand::Room(RoomCommand::SetTag {
            request_id,
            room_id,
            tag,
            order,
        }) => {
            assert_eq!(request_id, fake_request_id(23));
            assert_eq!(room_id, "!room:example.org");
            assert_eq!(tag, RoomTagKind::Favourite);
            assert_eq!(order, Some(0.25));
        }
        other => panic!("unexpected command: {other:?}"),
    }

    match build_remove_room_tag_command(
        fake_request_id(24),
        "!room:example.org".to_owned(),
        RoomTagKind::LowPriority,
    ) {
        CoreCommand::Room(RoomCommand::RemoveTag {
            request_id,
            room_id,
            tag,
        }) => {
            assert_eq!(request_id, fake_request_id(24));
            assert_eq!(room_id, "!room:example.org");
            assert_eq!(tag, RoomTagKind::LowPriority);
        }
        other => panic!("unexpected command: {other:?}"),
    }

    match build_pin_event_command(
        fake_request_id(25),
        "!room:example.org".to_owned(),
        "$event:example.org".to_owned(),
    ) {
        CoreCommand::Room(RoomCommand::PinEvent {
            request_id,
            room_id,
            event_id,
        }) => {
            assert_eq!(request_id, fake_request_id(25));
            assert_eq!(room_id, "!room:example.org");
            assert_eq!(event_id, "$event:example.org");
        }
        other => panic!("unexpected command: {other:?}"),
    }

    match build_unpin_event_command(
        fake_request_id(26),
        "!room:example.org".to_owned(),
        "$event:example.org".to_owned(),
    ) {
        CoreCommand::Room(RoomCommand::UnpinEvent {
            request_id,
            room_id,
            event_id,
        }) => {
            assert_eq!(request_id, fake_request_id(26));
            assert_eq!(room_id, "!room:example.org");
            assert_eq!(event_id, "$event:example.org");
        }
        other => panic!("unexpected command: {other:?}"),
    }

    match build_query_directory_command(
        fake_request_id(27),
        Some("public rooms".to_owned()),
        Some("example.org".to_owned()),
        Some(20),
        Some("page-2".to_owned()),
    ) {
        CoreCommand::Room(RoomCommand::QueryDirectory { request_id, query }) => {
            assert_eq!(request_id, fake_request_id(27));
            assert_eq!(query.term.as_deref(), Some("public rooms"));
            assert_eq!(query.server_name.as_deref(), Some("example.org"));
            assert_eq!(query.limit, Some(20));
            assert_eq!(query.since.as_deref(), Some("page-2"));
        }
        other => panic!("unexpected command: {other:?}"),
    }

    match build_join_directory_room_command(
        fake_request_id(28),
        "#public:example.org".to_owned(),
        vec!["example.org".to_owned()],
    )
    .expect("directory join should build a command")
    {
        CoreCommand::Room(RoomCommand::JoinDirectoryRoom {
            request_id,
            room_id_or_alias,
            via_servers,
        }) => {
            assert_eq!(request_id, fake_request_id(28));
            assert_eq!(room_id_or_alias, "#public:example.org");
            assert_eq!(via_servers, vec!["example.org".to_owned()]);
        }
        other => panic!("unexpected command: {other:?}"),
    }

    assert!(
        build_join_directory_room_command(fake_request_id(29), "   ".to_owned(), Vec::new(),)
            .is_none()
    );

    match build_join_room_command(fake_request_id(290), " !child:example.org ".to_owned())
        .expect("room join should build a command")
    {
        CoreCommand::Room(RoomCommand::JoinRoom {
            request_id,
            room_id,
        }) => {
            assert_eq!(request_id, fake_request_id(290));
            assert_eq!(room_id, "!child:example.org");
        }
        other => panic!("unexpected command: {other:?}"),
    }

    assert!(build_join_room_command(fake_request_id(291), "   ".to_owned()).is_none());

    match build_load_room_settings_command(fake_request_id(30), "!room:example.org".to_owned()) {
        CoreCommand::Room(RoomCommand::LoadRoomSettings {
            request_id,
            room_id,
        }) => {
            assert_eq!(request_id, fake_request_id(30));
            assert_eq!(room_id, "!room:example.org");
        }
        other => panic!("unexpected command: {other:?}"),
    }

    match build_force_rotate_outbound_session_command(
        fake_request_id(301),
        "!room:example.org".to_owned(),
    ) {
        CoreCommand::Room(RoomCommand::ForceRotateOutboundSession {
            request_id,
            room_id,
        }) => {
            assert_eq!(request_id, fake_request_id(301));
            assert_eq!(room_id, "!room:example.org");
        }
        other => panic!("unexpected command: {other:?}"),
    }

    for (offset, change) in [
        (
            31,
            RoomSettingChange::Name(Some("Private room name".to_owned())),
        ),
        (
            32,
            RoomSettingChange::Topic(Some("Private room topic".to_owned())),
        ),
        (
            33,
            RoomSettingChange::AvatarUrl(Some("mxc://example.org/private".to_owned())),
        ),
        (34, RoomSettingChange::JoinRule(RoomJoinRule::Invite)),
        (
            137,
            RoomSettingChange::AccessPolicy(koushi_state::RoomAccessPolicy::new(
                RoomJoinRule::Restricted,
                vec!["!space:example.org".to_owned()],
            )),
        ),
        (
            35,
            RoomSettingChange::HistoryVisibility(RoomHistoryVisibility::Shared),
        ),
    ] {
        match build_update_room_setting_command(
            fake_request_id(offset),
            "!room:example.org".to_owned(),
            change.clone(),
        ) {
            CoreCommand::Room(RoomCommand::UpdateRoomSetting {
                request_id,
                room_id,
                change: routed_change,
            }) => {
                assert_eq!(request_id, fake_request_id(offset));
                assert_eq!(room_id, "!room:example.org");
                assert_eq!(routed_change, change);
            }
            other => panic!("unexpected command: {other:?}"),
        }
    }

    match build_moderate_room_member_command(
        fake_request_id(36),
        "!room:example.org".to_owned(),
        "@target:example.org".to_owned(),
        RoomModerationAction::Kick,
        Some("private reason".to_owned()),
    ) {
        CoreCommand::Room(RoomCommand::ModerateRoomMember {
            request_id,
            room_id,
            target_user_id,
            action,
            reason,
        }) => {
            assert_eq!(request_id, fake_request_id(36));
            assert_eq!(room_id, "!room:example.org");
            assert_eq!(target_user_id, "@target:example.org");
            assert_eq!(action, RoomModerationAction::Kick);
            assert_eq!(reason.as_deref(), Some("private reason"));
        }
        other => panic!("unexpected command: {other:?}"),
    }

    match build_send_reply_command(
        fake_request_id(23),
        active_account_key.clone(),
        room_id.clone(),
        "desktop-reply-1".to_owned(),
        "$root".to_owned(),
        ComposerDocument::from_plain_text("reply body"),
    )
    .expect("send_reply should build a command")
    {
        CoreCommand::Timeline(TimelineCommand::SendReply {
            request_id,
            key,
            transaction_id,
            in_reply_to_event_id,
            document,
        }) => {
            assert_eq!(request_id, fake_request_id(23));
            assert_eq!(key.account_key, active_account_key);
            assert_eq!(
                key.kind,
                koushi_protocol::TimelineKind::Room {
                    room_id: room_id.clone()
                }
            );
            assert_eq!(transaction_id, "desktop-reply-1");
            assert_eq!(in_reply_to_event_id, "$root");
            assert_eq!(document.plain_body(), "reply body");
        }
        other => panic!("unexpected command: {other:?}"),
    }

    match build_send_thread_reply_command(
        fake_request_id(24),
        active_account_key.clone(),
        room_id.clone(),
        "$root".to_owned(),
        "desktop-thread-reply-1".to_owned(),
        ComposerDocument::from_plain_text("thread reply body"),
    )
    .expect("send_thread_reply should build a command")
    {
        CoreCommand::Timeline(TimelineCommand::SendReply {
            request_id,
            key,
            transaction_id,
            in_reply_to_event_id,
            document,
        }) => {
            assert_eq!(request_id, fake_request_id(24));
            assert_eq!(key.account_key, active_account_key);
            assert_eq!(
                key.kind,
                koushi_protocol::TimelineKind::Thread {
                    room_id: room_id.clone(),
                    root_event_id: "$root".to_owned(),
                }
            );
            assert_eq!(transaction_id, "desktop-thread-reply-1");
            assert_eq!(in_reply_to_event_id, "$root");
            assert_eq!(document.plain_body(), "thread reply body");
        }
        other => panic!("unexpected command: {other:?}"),
    }

    match build_set_thread_composer_draft_command(
        fake_request_id(21),
        active_session_key.clone(),
        room_id.clone(),
        "$root".to_owned(),
        "thread draft".into(),
        9.into(),
    ) {
        CoreCommand::App(AppCommand::SetThreadComposerDraft {
            request_id,
            expected_account,
            room_id: command_room_id,
            root_event_id,
            document,
            revision,
        }) => {
            assert_eq!(request_id, fake_request_id(21));
            assert_eq!(expected_account, active_session_key);
            assert_eq!(command_room_id, room_id);
            assert_eq!(root_event_id, "$root");
            assert_eq!(document.plain_body(), "thread draft");
            assert_eq!(revision, 9.into());
        }
        other => panic!("unexpected command: {other:?}"),
    }

    match build_set_composer_draft_command(
        fake_request_id(22),
        active_session_key.clone(),
        room_id.clone(),
        "room draft".into(),
        10.into(),
    ) {
        CoreCommand::App(AppCommand::SetComposerDraft {
            request_id,
            expected_account,
            room_id: command_room_id,
            document,
            revision,
        }) => {
            assert_eq!(request_id, fake_request_id(22));
            assert_eq!(expected_account, active_session_key);
            assert_eq!(command_room_id, room_id);
            assert_eq!(document.plain_body(), "room draft");
            assert_eq!(revision, 10.into());
        }
        other => panic!("unexpected command: {other:?}"),
    }

    match build_open_activity_command(fake_request_id(37)) {
        CoreCommand::App(AppCommand::OpenActivity { request_id }) => {
            assert_eq!(request_id, fake_request_id(37));
        }
        other => panic!("unexpected command: {other:?}"),
    }

    match build_set_activity_tab_command(fake_request_id(38), ActivityTab::Unread) {
        CoreCommand::App(AppCommand::SetActivityTab { request_id, tab }) => {
            assert_eq!(request_id, fake_request_id(38));
            assert_eq!(tab, ActivityTab::Unread);
        }
        other => panic!("unexpected command: {other:?}"),
    }

    match build_paginate_activity_command(
        fake_request_id(39),
        ActivityTab::Recent,
        Some("page-2".to_owned()),
    ) {
        CoreCommand::App(AppCommand::PaginateActivity {
            request_id,
            tab,
            cursor,
        }) => {
            assert_eq!(request_id, fake_request_id(39));
            assert_eq!(tab, ActivityTab::Recent);
            assert_eq!(cursor.as_deref(), Some("page-2"));
        }
        other => panic!("unexpected command: {other:?}"),
    }

    assert!(matches!(
        build_paginate_activity_command(
            fake_request_id(40),
            ActivityTab::Unread,
            Some("  ".to_owned())
        ),
        CoreCommand::App(AppCommand::PaginateActivity { cursor: None, .. })
    ));

    let target = ActivityMarkReadTarget::Room {
        room_id: "!room:example.org".to_owned(),
        up_to_event_id: "$event:example.org".to_owned(),
    };
    match build_mark_activity_read_command(fake_request_id(41), target.clone()) {
        CoreCommand::App(AppCommand::MarkActivityRead {
            request_id,
            target: routed_target,
        }) => {
            assert_eq!(request_id, fake_request_id(41));
            assert_eq!(routed_target, target);
        }
        other => panic!("unexpected command: {other:?}"),
    }

    match build_close_activity_command(fake_request_id(42)) {
        CoreCommand::App(AppCommand::CloseActivity { request_id }) => {
            assert_eq!(request_id, fake_request_id(42));
        }
        other => panic!("unexpected command: {other:?}"),
    }

    match build_retry_activity_resolution_command(fake_request_id(43)) {
        CoreCommand::App(AppCommand::RetryActivityResolution { request_id }) => {
            assert_eq!(request_id, fake_request_id(43));
        }
        other => panic!("unexpected command: {other:?}"),
    }

    let files_scope = koushi_state::FilesViewScope::Room {
        room_id: "!room:example.org".to_owned(),
    };
    let files_filter = koushi_state::AttachmentFilter {
        kinds: vec![koushi_state::AttachmentKind::Image],
        filename_query: Some("cat".to_owned()),
    };
    match build_open_files_view_command(
        fake_request_id(65),
        files_scope.clone(),
        files_filter.clone(),
        koushi_state::AttachmentSort::Filename,
    ) {
        CoreCommand::App(AppCommand::OpenFilesView {
            request_id,
            scope,
            filter,
            sort,
        }) => {
            assert_eq!(request_id, fake_request_id(65));
            assert_eq!(scope, files_scope);
            assert_eq!(filter, files_filter);
            assert!(matches!(sort, koushi_state::AttachmentSort::Filename));
        }
        other => panic!("unexpected command: {other:?}"),
    }

    match build_close_files_view_command(fake_request_id(66)) {
        CoreCommand::App(AppCommand::CloseFilesView { request_id }) => {
            assert_eq!(request_id, fake_request_id(66));
        }
        other => panic!("unexpected command: {other:?}"),
    }

    match build_open_thread_command(
        fake_request_id(67),
        "!room:example.org".to_owned(),
        "$root:example.org".to_owned(),
        ThreadOpenIntent::NewThreadDraft,
    ) {
        CoreCommand::App(AppCommand::OpenThread {
            request_id, intent, ..
        }) => {
            assert_eq!(request_id, fake_request_id(67));
            assert_eq!(intent, ThreadOpenIntent::NewThreadDraft);
        }
        other => panic!("unexpected command: {other:?}"),
    }

    match build_update_room_member_role_command(
        fake_request_id(37),
        "!room:example.org".to_owned(),
        "@target:example.org".to_owned(),
        50,
    ) {
        CoreCommand::Room(RoomCommand::UpdateRoomMemberRole {
            request_id,
            room_id,
            target_user_id,
            power_level,
        }) => {
            assert_eq!(request_id, fake_request_id(37));
            assert_eq!(room_id, "!room:example.org");
            assert_eq!(target_user_id, "@target:example.org");
            assert_eq!(power_level, 50);
        }
        other => panic!("unexpected command: {other:?}"),
    }
}

#[test]
fn tauri_command_routes_redact_secret_bearing_values_from_debug() {
    let account_key = AccountKey("@alice:example.org".to_owned());
    let room_id = "!room:example.org".to_owned();
    let login = build_submit_login_command(
        fake_request_id(16),
        LoginRequest {
            homeserver: "https://matrix.example.org".to_owned(),
            username: "alice".to_owned(),
            password: AuthSecret::new("password-123"),
            device_display_name: Some("Laptop".to_owned()),
        },
        DisplayPlatform::Linux,
    );
    let recovery =
        build_submit_recovery_command(fake_request_id(17), AuthSecret::new("recovery-123"));
    let send = build_send_text_command(
        fake_request_id(18),
        account_key.clone(),
        room_id.clone(),
        "desktop-18".to_owned(),
        ComposerDocument::from_plain_text("sensitive body"),
    )
    .expect("send_text should build a command");
    let edit = build_edit_message_command(
        fake_request_id(19),
        account_key,
        room_id,
        "$event".to_owned(),
        ComposerDocument::from_plain_text("sensitive edit body"),
    )
    .expect("edit_message should build a command");
    let download = build_download_media_command(
        fake_request_id(22),
        AccountKey("@alice:example.org".to_owned()),
        "!room:example.org".to_owned(),
        "$secret-media-event".to_owned(),
        None,
    )
    .expect("download_media should build a command");
    let search = build_submit_search_command(
        fake_request_id(20),
        "secret search terms".to_owned(),
        resolve_search_scope_from_active_room(
            SearchScopeKind::CurrentRoom,
            Some("!room:example.org".to_owned()),
            None,
        ),
    );
    let room_key_export = build_export_room_keys_command(
        fake_request_id(23),
        AuthSecret::new("room-key-transfer-phrase"),
    );
    let room_key_import = build_import_room_keys_command(
        fake_request_id(24),
        AuthSecret::new("room-key-transfer-phrase"),
    );
    let secure_backup_setup = build_bootstrap_secure_backup_command(
        fake_request_id(25),
        Some(AuthSecret::new("backup-setup-phrase")),
        koushi_state::SecureBackupSetupIntent::InitialSetup,
    );
    let secure_backup_change = build_change_secure_backup_passphrase_command(
        fake_request_id(26),
        AuthSecret::new("old-backup-phrase"),
        AuthSecret::new("new-backup-phrase"),
    );

    for (command, secret) in [
        (&login, "password-123"),
        (&recovery, "recovery-123"),
        (&send, "sensitive body"),
        (&edit, "sensitive edit body"),
        (&download, "$secret-media-event"),
        (&search, "secret search terms"),
        (&room_key_export, "/tmp/private-room-key-export.txt"),
        (&room_key_export, "room-key-transfer-phrase"),
        (&room_key_import, "/tmp/private-room-key-import.txt"),
        (&room_key_import, "room-key-transfer-phrase"),
        (&secure_backup_setup, "backup-setup-phrase"),
        (&secure_backup_setup, "/tmp/private-recovery-artifact.txt"),
        (&secure_backup_change, "old-backup-phrase"),
        (&secure_backup_change, "new-backup-phrase"),
        (&secure_backup_change, "/tmp/private-recovery-artifact.txt"),
    ] {
        let debug = format!("{command:?}");
        assert!(
            !debug.contains(secret),
            "Debug output leaked a secret: {debug}"
        );
    }
}

#[test]
fn tauri_diagnostics_record_without_stderr_environment_switch() {
    let request_id = RequestId {
        connection_id: koushi_protocol::RuntimeConnectionId(99),
        sequence: 7,
    };

    trace_tauri_timeline_command("submit", "diagnostic_test", request_id);
    trace_tauri_timeline_command_elapsed("done", "diagnostic_test", request_id, 3);

    let records = koushi_diagnostics::snapshot().records;
    assert!(records.iter().any(|record| {
        record.event.source == "desktop.timeline"
            && record.event.stage == "submit"
            && koushi_diagnostics::format_event(&record.event).contains("operation=diagnostic_test")
    }));
    assert!(records.iter().any(|record| {
        record.event.source == "desktop.timeline" && record.event.stage == "done"
    }));
}

/// #1427: both keyword commands route to the account-notifications core command
/// with the request the renderer asked for.
#[test]
fn account_notification_keyword_commands_route_their_request() {
    for request in [
        koushi_protocol::command::AccountNotificationsRequest::AddKeyword {
            pattern: "cake".to_owned(),
        },
        koushi_protocol::command::AccountNotificationsRequest::RemoveKeyword {
            rule_id: "org.matrix.desktop.notify.keyword.0123456789abcdef".to_owned(),
        },
    ] {
        match super::account::build_account_notifications_command(
            fake_request_id(4),
            request.clone(),
        ) {
            CoreCommand::Account(AccountCommand::AccountNotifications {
                request_id,
                request: routed,
            }) => {
                assert_eq!(request_id, fake_request_id(4));
                assert_eq!(routed, request);
            }
            other => panic!("unexpected command: {other:?}"),
        }
    }
}

/// #60: saved-messages Tauri commands route to `AccountCommand::SavedMessages`.
#[test]
fn saved_messages_commands_route_their_request() {
    for request in [
        koushi_protocol::command::SavedMessagesRequest::List,
        koushi_protocol::command::SavedMessagesRequest::Save {
            room_id: "!room:example.invalid".to_owned(),
            event_id: "$event:example.invalid".to_owned(),
        },
        koushi_protocol::command::SavedMessagesRequest::Unsave {
            room_id: "!room:example.invalid".to_owned(),
            event_id: "$event:example.invalid".to_owned(),
        },
    ] {
        match super::account::build_saved_messages_command(fake_request_id(5), request.clone()) {
            CoreCommand::Account(AccountCommand::SavedMessages {
                request_id,
                request: routed,
            }) => {
                assert_eq!(request_id, fake_request_id(5));
                assert_eq!(routed, request);
            }
            other => panic!("unexpected command: {other:?}"),
        }
    }
}

/// #52: image-pack Tauri commands route to `AccountCommand::ImagePacks`, and
/// `send_sticker` routes to `TimelineCommand::SendSticker`.
#[test]
fn image_packs_and_sticker_commands_route_their_request() {
    let scope = koushi_state::ImagePackScope::Account;
    for request in [
        koushi_protocol::command::ImagePacksRequest::List { room_id: None },
        koushi_protocol::command::ImagePacksRequest::LoadRoomPacks {
            room_id: "!room:example.invalid".to_owned(),
        },
        koushi_protocol::command::ImagePacksRequest::CreatePack {
            scope: scope.clone(),
            display_name: "Personal".to_owned(),
            attribution: None,
            usage: vec![koushi_state::ImagePackUsage::Emoticon],
        },
        koushi_protocol::command::ImagePacksRequest::DeletePack {
            scope: scope.clone(),
        },
        koushi_protocol::command::ImagePacksRequest::AddImage {
            scope: scope.clone(),
            shortcode: "wave".to_owned(),
            body: Some("Wave".to_owned()),
            usage: vec![koushi_state::ImagePackUsage::Sticker],
            source: koushi_protocol::command::ImagePackImageSource::Mxc {
                url: "mxc://example.invalid/wave".to_owned(),
                info: None,
            },
        },
        koushi_protocol::command::ImagePacksRequest::RemoveImage {
            scope: scope.clone(),
            shortcode: "wave".to_owned(),
        },
        koushi_protocol::command::ImagePacksRequest::SetShortcode {
            scope: scope.clone(),
            old_shortcode: "wave".to_owned(),
            new_shortcode: "hi".to_owned(),
        },
        koushi_protocol::command::ImagePacksRequest::ImportPack {
            scope: scope.clone(),
            json: "{}".to_owned(),
            replace: true,
        },
        koushi_protocol::command::ImagePacksRequest::ExportPack {
            scope: scope.clone(),
        },
        koushi_protocol::command::ImagePacksRequest::DownloadThumbnail {
            mxc_uri: "mxc://example.invalid/wave".to_owned(),
        },
    ] {
        match super::account::build_image_packs_command(fake_request_id(6), request.clone()) {
            CoreCommand::Account(AccountCommand::ImagePacks {
                request_id,
                request: routed,
            }) => {
                assert_eq!(request_id, fake_request_id(6));
                assert_eq!(routed, request);
            }
            other => panic!("unexpected command: {other:?}"),
        }
    }

    let account_key = AccountKey("@user:example.invalid".to_owned());
    match super::timeline::build_send_sticker_command(
        fake_request_id(7),
        account_key.clone(),
        "!room:example.invalid".to_owned(),
        None,
        "Wave sticker".to_owned(),
        "mxc://example.invalid/wave".to_owned(),
        None,
    )
    .expect("send_sticker should build a command")
    {
        CoreCommand::Timeline(TimelineCommand::SendSticker {
            request_id,
            key,
            body,
            url,
            info,
        }) => {
            assert_eq!(request_id, fake_request_id(7));
            assert_eq!(key.account_key, account_key);
            assert_eq!(
                key.kind,
                koushi_protocol::TimelineKind::Room {
                    room_id: "!room:example.invalid".to_owned()
                }
            );
            assert_eq!(body, "Wave sticker");
            assert_eq!(url, "mxc://example.invalid/wave");
            assert_eq!(info, None);
        }
        other => panic!("unexpected command: {other:?}"),
    }

    assert!(
        super::timeline::build_send_sticker_command(
            fake_request_id(8),
            account_key,
            "!room:example.invalid".to_owned(),
            None,
            "   ".to_owned(),
            "mxc://example.invalid/wave".to_owned(),
            None,
        )
        .is_none()
    );
}

#[test]
fn direct_message_start_creates_only_when_asked() {
    // #1702: a person-targeted start asks first; only an explicit request
    // creates the direct chat.
    assert_eq!(
        direct_message_missing_policy(false),
        koushi_protocol::command::DirectMessageMissingPolicy::Report
    );
    assert_eq!(
        direct_message_missing_policy(true),
        koushi_protocol::command::DirectMessageMissingPolicy::Create
    );

    let missing = serde_json::to_value(crate::dto::FrontendDirectMessageSettlement {
        settlement: command_settlement(7),
        status: crate::dto::FrontendDirectMessageStatus::Missing,
    })
    .expect("settlement serializes");
    assert_eq!(missing["status"], "missing");
    // The command settlement stays flattened beside the status.
    assert_eq!(missing["publishedGeneration"], 7);
    let opened = serde_json::to_value(crate::dto::FrontendDirectMessageSettlement {
        settlement: command_settlement(8),
        status: crate::dto::FrontendDirectMessageStatus::Opened,
    })
    .expect("settlement serializes");
    assert_eq!(opened["status"], "opened");
}
