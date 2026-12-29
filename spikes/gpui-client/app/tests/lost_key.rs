//! Signing in without the recovery key: what is asked, what is said before
//! anything is given up, and where a failure leads. Core's states are played.

extern crate gpui_kit as gpui;

use std::{sync::Arc, time::Duration};

use futures::channel::mpsc::{UnboundedSender, unbounded};
use gpui_kit::base::test_support::texts;
use gpui_kit::test::TestWindowExt as _;
use gpui_kit::{
    AppContext as _, Context, Entity, TestAppContext, VisualTestContext, Window, component::Root,
};
use koushi_gpui_bridge::{
    Bridge, BridgeMsg,
    migration::Staged,
    protocol::{RequestId, RuntimeConnectionId},
    state::{
        AppState, IdentityResetAuthType, IdentityResetState, KeptRecoveryKeyState, KeyUploadHealth,
        PendingKeyCountBucket, RoomKeyImportState, SecureBackupFailureDetail,
        SecureBackupFailureStage, SecureBackupFailureTransport, SecureBackupGateFailureKind,
        SecureBackupGateState, SessionAuthenticationMethod, SessionInfo, SessionLockReason,
        SessionState, SlidingSyncCapabilityFailureKind, TrustOperationFailureKind,
        VerificationAccountKind, VerificationGateFailureKind, VerificationGateState,
        VerificationMethod, VerificationMethodCapability,
    },
};
use koushi_gpui_client::{i18n::t, session::SessionView, store::Store};

const PAGE: &str = "https://account.example.invalid/reset";

struct Play<'a> {
    store: Entity<Store>,
    view: Entity<SessionView>,
    states: UnboundedSender<BridgeMsg>,
    cx: &'a mut VisualTestContext,
}

impl Play<'_> {
    fn show(&mut self, state: AppState) {
        self.states
            .unbounded_send(BridgeMsg::State(Arc::new(state)))
            .unwrap();
        self.draw();
    }

    fn draw(&mut self) {
        self.cx.run_until_parked();
        self.cx.update(|window, cx| window.draw(cx).clear(cx));
    }

    fn click(&mut self, id: &'static str) {
        self.cx.update(|window, cx| window.click(id, cx));
        self.draw();
    }

    fn view(
        &mut self,
        update: impl FnOnce(&mut SessionView, &mut Window, &mut Context<SessionView>),
    ) {
        let view = self.view.clone();
        self.cx
            .update(|window, cx| view.update(cx, |view, cx| update(view, window, cx)));
        self.draw();
    }

    fn has(&mut self, id: &'static str) -> bool {
        self.cx.update(|window, _| window.try_find(id).is_some())
    }

    fn painted(&mut self) -> Vec<String> {
        self.cx.update(|window, _| {
            texts(window)
                .into_iter()
                .map(|line| line.text().to_owned())
                .collect()
        })
    }

    fn label(&mut self, id: &'static str) -> Option<String> {
        self.cx.update(|window, _| {
            window
                .try_find(id)
                .and_then(|node| node.label().map(str::to_owned))
        })
    }

    fn finish_dialog_close(&mut self) {
        self.cx.executor().advance_clock(Duration::from_secs(1));
        self.draw();
        self.draw();
    }

    fn scroll_down(&mut self, id: &'static str, by: f32) {
        self.cx.update(|window, cx| {
            window.scroll(
                id,
                gpui_kit::ScrollDelta::Pixels(gpui_kit::point(gpui_kit::px(0.), gpui_kit::px(-by))),
                cx,
            );
        });
        self.draw();
        self.draw();
    }

    fn start_device_verification(&mut self) {
        self.click("verify-other-device");
        assert!(self.has("device-verification-confirm"));
        self.click("try-device-verification-anyway");
        self.finish_dialog_close();
    }
    /// Plays Core's answer to the reset just asked for, whose number only the
    /// screen knows.
    fn answer(&mut self, state: &AppState, answer: impl Fn(u64) -> IdentityResetState) {
        for request_id in 0..50 {
            let mut state = state.clone();
            state.e2ee_trust.identity_reset = answer(request_id);
            self.show(state);
        }
    }
}

fn play<'a>(cx: &'a mut TestAppContext, tag: &str, first: AppState) -> Play<'a> {
    cx.update(gpui_kit::init);
    // Core wakes tasks from threads of its own.
    cx.executor().allow_parking();
    let dir = std::env::temp_dir().join(format!("koushi-gpui-lost-{tag}-{}", std::process::id()));
    let (bridge, rx) = Bridge::start(dir).unwrap();
    drop(rx);
    let (states, msgs) = unbounded();
    let store = cx.new(|cx| Store::new(bridge, msgs, cx));
    let view_store = store.clone();
    let mut shown = None;
    let (_, cx) = cx.add_window_view(|window, cx| {
        let view = cx.new(|cx| SessionView::new(view_store, None, window, cx));
        shown = Some(view.clone());
        Root::new(view, window, cx)
    });
    let mut play = Play {
        store,
        view: shown.unwrap(),
        states,
        cx,
    };
    play.show(first);
    play
}

fn info() -> SessionInfo {
    SessionInfo {
        homeserver: "https://example.invalid".into(),
        user_id: "@member:example.invalid".into(),
        device_id: "DEVICE".into(),
        authentication_method: SessionAuthenticationMethod::Unknown,
    }
}

fn gate(backed_up_keys: Option<u64>) -> VerificationGateState {
    VerificationGateState {
        methods: vec![
            VerificationMethodCapability::ExistingDeviceSas,
            VerificationMethodCapability::RecoveryKey,
        ],
        account_kind: VerificationAccountKind::ExistingIdentity,
        failure: None,
        backed_up_keys,
    }
}

fn at_gate(gate: VerificationGateState) -> AppState {
    AppState {
        session: SessionState::AwaitingVerification { info: info(), gate },
        ..AppState::default()
    }
}

#[gpui::test]
fn a_beginner_gets_a_new_key_in_two_steps(cx: &mut TestAppContext) {
    let state = at_gate(gate(Some(0)));
    let mut play = play(cx, "beginner", state.clone());
    assert!(play.has("recover"));
    play.click("no-key");
    play.click("nothing-to-keep");
    // Nothing is at stake, so nothing alarming is said.
    assert!(play.has("start-over") && !play.has("keys-at-stake"));
    play.click("start-over");
    assert!(!play.has("start-over"));

    let awaiting = |request_id| IdentityResetState::AwaitingAuth {
        request_id,
        auth_type: IdentityResetAuthType::OAuth,
        approval_url: Some(PAGE.into()),
    };
    play.answer(&state, awaiting);
    assert_eq!(play.cx.opened_url(), None, "the user opens the page");
    play.click("approve");
    assert_eq!(play.cx.opened_url().as_deref(), Some(PAGE));
    play.answer(&state, |request_id| IdentityResetState::Resetting {
        request_id,
    });
    assert!(play.has("approve") && play.has("cancel-start-over"));

    // Too late: the user is told, and can try again from there.
    play.answer(&state, |request_id| IdentityResetState::Failed {
        request_id,
        kind: TrustOperationFailureKind::Timeout,
    });
    assert!(play.has("session-problem") && play.has("start-over"));
}

#[gpui::test]
fn cancelling_is_no_failure(cx: &mut TestAppContext) {
    let state = at_gate(gate(Some(0)));
    let mut play = play(cx, "cancel", state.clone());
    play.click("no-key");
    play.click("nothing-to-keep");
    play.click("start-over");
    play.answer(&state, |request_id| IdentityResetState::Failed {
        request_id,
        kind: TrustOperationFailureKind::Cancelled,
    });
    assert!(play.has("start-over") && !play.has("session-problem"));
    play.click("lost-key-back");
    play.click("lost-key-back");
    assert!(play.has("recover"));
}

#[gpui::test]
fn keys_on_the_server_are_mentioned_before_they_are_deleted(cx: &mut TestAppContext) {
    // Not knowing is not the same as nothing.
    for (tag, held) in [("held", Some(12)), ("unknown", None)] {
        let mut play = play(cx, tag, at_gate(gate(held)));
        play.click("no-key");
        play.click("keep-messages");
        // Another app could save them, so that is asked first.
        assert!(!play.has("start-over"));
        play.click("no-other-app");
        assert!(play.has("start-over") && play.has("keys-at-stake"));
    }
}

#[gpui::test]
fn an_account_without_a_key_is_not_asked_for_one(cx: &mut TestAppContext) {
    let mut gate = gate(Some(0));
    gate.methods.clear();
    gate.failure = Some(VerificationGateFailureKind::NoProofMethod);
    let mut play = play(cx, "keyless", at_gate(gate));
    assert!(!play.has("recover") && !play.has("session-problem"));
    assert!(play.has("no-key"));
}

#[gpui::test]
fn a_silent_device_leads_back_to_the_key(cx: &mut TestAppContext) {
    let verifying = |gate| AppState {
        session: SessionState::Verifying {
            info: info(),
            gate,
            method: VerificationMethod::ExistingDeviceSas,
            flow_id: 3,
            sas_emojis: Vec::new(),
        },
        ..AppState::default()
    };
    let failed = |failure| {
        let mut gate = gate(None);
        gate.failure = Some(failure);
        at_gate(gate)
    };
    let mut play = play(cx, "device", at_gate(gate(None)));
    play.start_device_verification();
    play.show(verifying(gate(None)));
    assert!(play.has("use-key"));
    play.show(failed(VerificationGateFailureKind::Timeout));
    assert!(play.has("recover") && play.has("session-problem"));
    assert!(!play.has("start-over"), "a failure never offers the reset");

    // The user changed their mind: nothing went wrong.
    play.start_device_verification();
    play.show(verifying(gate(None)));
    play.click("use-key");
    play.show(failed(VerificationGateFailureKind::Cancelled));
    assert!(play.has("recover") && !play.has("session-problem"));

    // Other emoji are a warning of their own.
    play.start_device_verification();
    play.show(verifying(gate(None)));
    play.show(failed(VerificationGateFailureKind::Mismatch));
    assert!(!play.has("recover") && play.has("use-key"));
    play.click("use-key");
    assert!(play.has("recover") && !play.has("session-problem"));
}

#[gpui::test]
fn device_verification_asks_before_starting_and_warns_on_duplicate_otk(cx: &mut TestAppContext) {
    let mut state = at_gate(gate(None));
    let mut play = play(cx, "device-confirm-otk", state.clone());
    assert!(!play.has("duplicate-one-time-key"));
    assert!(!play.has("device-verification-confirm"));

    // Opening device verification first shows the pre-flight guidance dialog.
    play.click("verify-other-device");
    assert!(play.has("device-verification-confirm"));
    let shown = play.painted();
    assert!(
        shown.contains(&t("gate.deviceVerificationDialogTitle").to_string()),
        "{shown:?}"
    );
    assert!(
        shown.contains(&t("gate.deviceVerificationDialogPrepare").to_string()),
        "{shown:?}"
    );
    assert!(
        shown.contains(&t("gate.deviceVerificationDialogCopy").to_string()),
        "{shown:?}"
    );
    assert!(play.has("device-verification-use-key"));
    assert_eq!(
        play.label("try-device-verification-anyway").as_deref(),
        Some(t("gate.tryDeviceVerificationAnyway").as_ref())
    );

    // Choosing the recovery key closes the dialog without starting device verification.
    play.click("device-verification-use-key");
    play.finish_dialog_close();
    assert!(!play.has("device-verification-confirm"));
    let mut mismatch = gate(None);
    mismatch.failure = Some(VerificationGateFailureKind::Mismatch);
    play.show(at_gate(mismatch.clone()));
    assert!(play.has("recover") && !play.has("use-key") && !play.has("session-problem"));

    // Cancelling the dialog also closes it without starting device verification.
    play.show(state.clone());
    play.click("verify-other-device");
    assert!(play.has("device-verification-confirm"));
    play.click("device-verification-cancel");
    play.finish_dialog_close();
    assert!(!play.has("device-verification-confirm"));
    play.show(at_gate(mismatch));
    assert!(play.has("recover") && !play.has("use-key") && !play.has("session-problem"));

    // "Use recovery key" is only offered when Core offers a recovery key or security phrase.
    let mut device_only = gate(None);
    device_only.methods = vec![VerificationMethodCapability::ExistingDeviceSas];
    play.show(at_gate(device_only));
    play.click("verify-other-device");
    assert!(play.has("device-verification-confirm"));
    assert!(!play.has("device-verification-use-key"));

    // Leaving Screen::Verify closes the confirmation dialog rather than leaving it behind.
    play.show(AppState {
        session: SessionState::Locked(info()),
        session_lock_reason: Some(SessionLockReason::UnknownToken { soft_logout: true }),
        ..AppState::default()
    });
    play.finish_dialog_close();
    assert!(!play.has("device-verification-confirm"));

    let mut phrase_gate = gate(None);
    phrase_gate.methods = vec![
        VerificationMethodCapability::ExistingDeviceSas,
        VerificationMethodCapability::SecurityPhrase,
    ];
    play.show(at_gate(phrase_gate));
    play.click("verify-other-device");
    assert!(play.has("device-verification-confirm"));
    assert!(play.has("device-verification-use-key"));
    play.click("device-verification-cancel");
    play.finish_dialog_close();
    assert!(!play.has("device-verification-confirm"));

    // A duplicate one-time key upload surfaces the warning on the verification gate.
    state.e2ee_trust.key_upload = KeyUploadHealth::DuplicateOneTimeKey;
    play.show(state.clone());
    assert!(play.has("duplicate-one-time-key"));
    let shown = play.painted();
    assert!(
        shown.contains(&t("gate.duplicateOneTimeKeyTitle").to_string()),
        "{shown:?}"
    );
    assert!(
        shown.contains(&t("gate.duplicateOneTimeKeyCopy").to_string()),
        "{shown:?}"
    );

    // The warning stays visible while waiting for another device's verification.
    let mut verifying = AppState {
        session: SessionState::Verifying {
            info: info(),
            gate: gate(None),
            method: VerificationMethod::ExistingDeviceSas,
            flow_id: 9,
            sas_emojis: Vec::new(),
        },
        ..AppState::default()
    };
    verifying.e2ee_trust.key_upload = KeyUploadHealth::DuplicateOneTimeKey;
    play.show(verifying);
    assert!(play.has("use-key") && play.has("duplicate-one-time-key"));

    // The warning also stays visible across the lost-key and identity-reset sub-screens.
    play.show(state.clone());
    play.click("no-key");
    assert!(play.has("nothing-to-keep") && play.has("duplicate-one-time-key"));
    play.click("nothing-to-keep");
    assert!(play.has("start-over") && play.has("duplicate-one-time-key"));
    play.click("start-over");
    assert!(!play.has("start-over") && play.has("duplicate-one-time-key"));
    play.answer(&state, |request_id| IdentityResetState::AwaitingAuth {
        request_id,
        auth_type: IdentityResetAuthType::OAuth,
        approval_url: Some(PAGE.into()),
    });
    assert!(play.has("approve") && play.has("duplicate-one-time-key"));
}

#[gpui::test]
fn setup_gate_offers_element_migration_and_locked_screen_names_account(cx: &mut TestAppContext) {
    let setup = AppState {
        session: SessionState::Ready(info()),
        secure_backup_gate: SecureBackupGateState::SetupRequired,
        ..AppState::default()
    };
    let mut play = play(cx, "setup-migrate-locked", setup);
    assert!(play.has("migrate-offer"));
    let shown = play.painted();
    assert!(
        shown.contains(&t("gate.migrateOfferCopy").to_string()),
        "{shown:?}"
    );
    assert_eq!(
        play.label("migrate-from-element").as_deref(),
        Some(t("gate.migrateOffer").as_ref())
    );
    play.click("migrate-from-element");
    assert!(play.cx.debug_bounds("migration").is_some());

    // Closing back to setup leaves the gate intact without opening Settings.
    play.scroll_down("import-room-keys", 600.);
    play.click("migrate-create-backup");
    play.finish_dialog_close();
    assert!(play.cx.debug_bounds("migration").is_none());
    assert!(!play.has("settings-scope"));
    assert!(play.has("bootstrap"));

    // Both soft-locked and expired sessions identify the locked Matrix account.
    for soft_logout in [true, false] {
        let locked = AppState {
            session: SessionState::Locked(info()),
            session_lock_reason: Some(SessionLockReason::UnknownToken { soft_logout }),
            ..AppState::default()
        };
        play.show(locked);
        assert!(play.has("locked-account"));
        let shown = play.painted();
        assert!(
            shown.contains(&t("settings.matrixAccount").to_string()),
            "{shown:?}"
        );
        assert!(
            shown.contains(&"@member:example.invalid".to_string()),
            "{shown:?}"
        );
    }
}

#[gpui::test]
fn migration_create_backup_opens_encryption_settings_outside_the_gate(cx: &mut TestAppContext) {
    let readable = AppState {
        session: SessionState::Ready(info()),
        secure_backup_gate: SecureBackupGateState::Inactive,
        ..AppState::default()
    };
    let mut play = play(cx, "migrate-to-encryption", readable);
    let store = play.store.clone();
    play.cx.update(|window, cx| {
        koushi_gpui_client::settings::migration::open(store, window, cx);
    });
    play.draw();
    assert!(play.cx.debug_bounds("migration").is_some());

    // Outside the gate, "Create a backup" closes Migration and opens Settings on Encryption.
    play.scroll_down("import-room-keys", 600.);
    play.click("migrate-create-backup");
    play.finish_dialog_close();
    assert!(play.cx.debug_bounds("migration").is_none());
    assert!(play.has("settings-scope"));
    assert!(play.has("secure-backup-gate-status"));
}

#[gpui::test]
fn a_signed_in_account_that_owes_a_key_makes_it_here(cx: &mut TestAppContext) {
    let owing = |secure_backup_gate| AppState {
        session: SessionState::Ready(info()),
        secure_backup_gate,
        ..AppState::default()
    };
    let mut play = play(cx, "owing", owing(SecureBackupGateState::SetupRequired));
    assert!(play.has("bootstrap"));
    play.show(owing(SecureBackupGateState::RecoveryKeyDeliveryRequired));
    assert!(play.has("bootstrap"));
    play.show(owing(SecureBackupGateState::ExistingBackupNeedsRecovery {
        failure: None,
    }));
    assert!(play.has("recover") && play.has("no-key"));
}

#[gpui::test]
fn element_on_this_computer_is_offered_first(cx: &mut TestAppContext) {
    let state = at_gate(gate(Some(12)));
    let mut play = play(cx, "element", state.clone());
    play.view(|view, _, _| view.element_found());
    play.click("no-key");
    assert!(play.has("take-element-keys") && !play.has("nothing-to-keep"));

    // This build may not touch another app, so asking fails, and says so.
    play.click("take-element-keys");
    assert!(play.has("session-problem") && play.has("take-element-keys"));

    // Element answers, and Core stores what it handed over.
    play.view(|view, window, cx| view.waiting_for_element(window, cx));
    assert!(!play.has("take-element-keys"));
    let request = RequestId {
        connection_id: RuntimeConnectionId(1),
        sequence: 7,
    };
    play.view(|view, window, cx| {
        let staged = Staged {
            request,
            keys: 15,
            rooms: 2,
        };
        view.element_answered(Ok(staged), window, cx)
    });
    let mut stored = state.clone();
    stored.e2ee_trust.key_management.room_key_import = RoomKeyImportState::Imported {
        request_id: 7,
        imported_count: 15,
        total_count: 15,
    };
    play.show(stored);
    // What Element did not have is lost, so the server's keys still count.
    assert!(play.has("start-over") && play.has("element-keys-taken") && play.has("keys-at-stake"));
}

#[gpui::test]
fn without_element_the_question_comes_first(cx: &mut TestAppContext) {
    let mut play = play(cx, "no-element", at_gate(gate(Some(12))));
    play.click("no-key");
    assert!(play.has("nothing-to-keep") && !play.has("take-element-keys"));
}

#[gpui::test]
fn a_saved_key_file_fills_the_field(cx: &mut TestAppContext) {
    let mut play = play(cx, "key-file", at_gate(gate(None)));
    let file = std::env::temp_dir().join(format!("koushi-gpui-key-{}.txt", std::process::id()));
    std::fs::write(&file, "EsTb 0000 0000 synthetic\r\n").unwrap();
    play.view(|view, window, cx| view.key_file_chosen(&file, window, cx));
    assert!(!play.has("session-problem"));

    for other in ["", "one line\nanother line\n", &"x".repeat(5000)] {
        std::fs::write(&file, other).unwrap();
        play.view(|view, window, cx| view.key_file_chosen(&file, window, cx));
        assert!(play.has("session-problem"));
    }
    std::fs::remove_file(file).unwrap();
}

#[gpui::test]
fn a_kept_key_is_offered_where_there_is_one(cx: &mut TestAppContext) {
    let mut state = at_gate(gate(None));
    let mut play = play(cx, "kept", state.clone());
    assert!(!play.has("use-kept-key") && play.has("keep-key-here"));
    state.e2ee_trust.key_management.kept_recovery_key = KeptRecoveryKeyState::Kept;
    play.show(state);
    // Another key can still be entered.
    assert!(play.has("use-kept-key") && play.has("recover"));
}

#[gpui::test]
fn a_server_that_cannot_be_used_can_be_left_for_another(cx: &mut TestAppContext) {
    let blocked = AppState {
        session: SessionState::CapabilityBlocked {
            info: info(),
            failure: SlidingSyncCapabilityFailureKind::Unreachable,
        },
        ..AppState::default()
    };
    let mut play = play(cx, "blocked", blocked);
    assert!(play.cx.debug_bounds("blocked-server").is_some());
    assert!(play.has("retry"));
    play.click("change-homeserver");
    assert!(play.has("sign-out"));
}

#[gpui::test]
fn secure_backup_gate_shows_states_progress_and_structured_failures(cx: &mut TestAppContext) {
    let with_gate = |secure_backup_gate| AppState {
        session: SessionState::Ready(info()),
        secure_backup_gate,
        ..AppState::default()
    };

    let mut play = play(
        cx,
        "backup-states",
        with_gate(SecureBackupGateState::BlockedFailed {
            failure: SecureBackupGateFailureKind::Unauthorized,
            detail: Some(SecureBackupFailureDetail {
                stage: SecureBackupFailureStage::InspectServerTrust,
                transport: SecureBackupFailureTransport::HttpResponse,
                http_status: Some(401),
                matrix_error_kind: None,
                retryable: false,
            }),
        }),
    );
    assert!(play.has("retry"));
    assert!(play.has("session-problem"));
    assert!(play.has("secure-backup-action"));
    let shown = play.painted();
    assert!(
        shown
            .iter()
            .any(|s| s == t("gate.secureBackupFailureUnauthorized").as_ref()),
        "{shown:?}"
    );
    assert!(
        shown
            .iter()
            .any(|s| s == t("gate.secureBackupActionSignInAgain").as_ref()),
        "{shown:?}"
    );

    play.show(with_gate(
        SecureBackupGateState::ExistingBackupNeedsRecovery {
            failure: Some(SecureBackupGateFailureKind::BackupKeyMismatch),
        },
    ));
    let shown = play.painted();
    assert!(
        shown
            .iter()
            .any(|s| s == t("gate.secureBackupFailureBackupKeyMismatch").as_ref()),
        "{shown:?}"
    );

    play.show(with_gate(SecureBackupGateState::UploadingExistingKeys {
        pending: PendingKeyCountBucket::One,
    }));
    let shown = play.painted();
    assert!(
        shown
            .iter()
            .any(|s| s == t("gate.secureBackupUploading").as_ref()),
        "{shown:?}"
    );
    assert!(
        shown
            .iter()
            .any(|s| s == t("gate.secureBackupPendingOne").as_ref()),
        "{shown:?}"
    );

    play.show(with_gate(SecureBackupGateState::DegradedRetrying {
        failure: SecureBackupGateFailureKind::Timeout,
        detail: Some(SecureBackupFailureDetail {
            stage: SecureBackupFailureStage::FirstSync,
            transport: SecureBackupFailureTransport::Timeout,
            http_status: None,
            matrix_error_kind: None,
            retryable: true,
        }),
    }));
    let shown = play.painted();
    assert!(
        shown
            .iter()
            .any(|s| s == t("gate.secureBackupRetrying").as_ref()),
        "{shown:?}"
    );
    assert!(
        shown
            .iter()
            .any(|s| s == t("gate.secureBackupRuntimeDegraded").as_ref()),
        "{shown:?}"
    );
    assert!(
        shown
            .iter()
            .any(|s| s == t("gate.secureBackupDetailFirstSync").as_ref()),
        "{shown:?}"
    );
    assert!(
        shown
            .iter()
            .any(|s| s == t("gate.secureBackupActionRetry").as_ref()),
        "{shown:?}"
    );

    play.show(with_gate(SecureBackupGateState::Inactive));
    let shown = play.painted();
    assert!(
        shown
            .iter()
            .any(|s| s == t("gate.secureBackupInactive").as_ref()),
        "{shown:?}"
    );
}
