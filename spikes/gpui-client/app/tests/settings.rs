//! The settings dialog: which pages each dialog lists, and that the switches
//! show what Core's snapshot says, so a change Core did not confirm never looks
//! saved.

extern crate gpui_kit as gpui;

use std::sync::Arc;

use gpui_kit::base::test_support::texts;
use gpui_kit::test::TestWindowExt as _;
use gpui_kit::{
    AppContext as _, Context, Entity, IntoElement, Render, TestAppContext, VisualTestContext,
    Window, component::Root, div,
};
use koushi_gpui_bridge::{
    Bridge, BridgeMsg,
    accounts::{Accounts, Credentials},
    protocol::{AppCommand, CoreCommand, RequestId, RuntimeConnectionId},
    state::{
        AppState, AuthSecret, DisplayDensity, SecureBackupFailureDetail, SecureBackupFailureStage,
        SecureBackupFailureTransport, SecureBackupGateFailureKind, SecureBackupGateState,
        SessionAuthenticationMethod, SessionInfo, SessionState, SyncState,
    },
};
use koushi_gpui_client::{
    i18n::t,
    settings::{Page, SettingsDialog},
    store::{DispatchedCommand, Store},
};
use koushi_key::InMemoryCredentialBackend;

struct Empty;

impl Render for Empty {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
    }
}

fn open<'a>(
    cx: &'a mut TestAppContext,
    tag: &'static str,
    state: AppState,
    page: Page,
) -> (Entity<Store>, &'a mut VisualTestContext) {
    cx.update(gpui_kit::init);
    // Core wakes tasks from threads of its own.
    cx.executor().allow_parking();
    let dir =
        std::env::temp_dir().join(format!("koushi-gpui-settings-{tag}-{}", std::process::id()));
    let (bridge, rx) = Bridge::start(dir).unwrap();
    drop(rx);
    open_over(cx, bridge, state, page)
}

fn open_over(
    cx: &mut TestAppContext,
    bridge: Bridge,
    state: AppState,
    page: Page,
) -> (Entity<Store>, &mut VisualTestContext) {
    let msgs = futures::stream::iter(vec![BridgeMsg::State(Arc::new(state))]);
    let store = cx.new(|cx| Store::new(bridge, msgs, cx));
    let (_root, cx) = cx.add_window_view(|window, cx| {
        let view = cx.new(|_| Empty);
        Root::new(view, window, cx)
    });
    let shared = store.clone();
    cx.update(|window, cx| {
        SettingsDialog::open_page(shared, page, window, cx);
    });
    for _ in 0..4 {
        cx.run_until_parked();
        cx.update(|window, cx| {
            window.draw(cx).clear(cx);
        });
    }
    (store, cx)
}

fn exists(cx: &mut VisualTestContext, id: &'static str) -> bool {
    cx.update(|window, _| window.try_find(id).is_some())
}

/// The texts painted by the encryption page over accounts with `credentials`.
fn encryption_page_texts(
    cx: &mut TestAppContext,
    tag: &str,
    credentials: Credentials,
) -> Vec<String> {
    cx.update(gpui_kit::init);
    cx.executor().allow_parking();
    let dir =
        std::env::temp_dir().join(format!("koushi-gpui-settings-{tag}-{}", std::process::id()));
    let (accounts, _events) = Accounts::start(dir, credentials).unwrap();
    let (bridge, rx) = accounts.open();
    drop(rx);
    let (_store, cx) = open_over(cx, bridge, AppState::default(), Page::Encryption);
    cx.update(|window, _| {
        texts(window)
            .iter()
            .map(|line| line.text().to_string())
            .collect()
    })
}

/// The name of this system's credential store.
fn os_store_name() -> Option<String> {
    let id = match std::env::consts::OS {
        "macos" => "settings.credentialStoreMacos",
        "windows" => "settings.credentialStoreWindows",
        "linux" => "settings.credentialStoreLinux",
        _ => return None,
    };
    Some(t(id).to_string())
}

fn painted(texts: &[String], id: &str) -> bool {
    texts.iter().any(|text| *text == t(id).as_ref())
}

#[gpui::test]
fn the_encryption_page_names_the_system_credential_store(cx: &mut TestAppContext) {
    // Memory stands in for the system's store: no real keychain is touched.
    let backend = Arc::new(InMemoryCredentialBackend::default());
    let shown = encryption_page_texts(cx, "system-store", Credentials::System(backend));
    assert!(painted(&shown, "settings.localStoreLabel"), "{shown:?}");
    assert!(painted(&shown, "settings.localStore"), "{shown:?}");
    let name = os_store_name();
    assert_eq!(
        painted(&shown, "settings.credentialStore"),
        name.is_some(),
        "{shown:?}"
    );
    if let Some(name) = name {
        assert!(shown.contains(&name), "{name}: {shown:?}");
    }
}

#[gpui::test]
fn the_encryption_page_names_no_credential_store_for_files(cx: &mut TestAppContext) {
    let shown = encryption_page_texts(cx, "file-store", Credentials::Files);
    assert!(painted(&shown, "settings.localStoreLabel"), "{shown:?}");
    assert!(painted(&shown, "settings.localStore"), "{shown:?}");
    assert!(!painted(&shown, "settings.credentialStore"), "{shown:?}");
    if let Some(name) = os_store_name() {
        assert!(!shown.contains(&name), "{name}: {shown:?}");
    }
}

#[gpui::test]
fn the_help_page_explains_user_trust_states(cx: &mut TestAppContext) {
    let (_store, cx) = open(cx, "help-user-trust", AppState::default(), Page::Help);
    let shown: Vec<String> = cx.update(|window, _| {
        texts(window)
            .iter()
            .map(|line| line.text().to_string())
            .collect()
    });
    for id in [
        "help.userTrust.title",
        "help.userTrust.unverifiedTitle",
        "help.userTrust.unverifiedBody",
        "help.userTrust.verifiedTitle",
        "help.userTrust.verifiedBody",
        "help.userTrust.identityResetTitle",
        "help.userTrust.identityResetBody",
    ] {
        assert!(painted(&shown, id), "{id}: {shown:?}");
    }
}

#[gpui::test]
fn each_dialog_lists_its_own_pages(cx: &mut TestAppContext) {
    let (_store, cx) = open(cx, "nav", AppState::default(), Page::Privacy);
    for id in [
        "settings-account",
        "settings-sessions",
        "settings-notifications",
        "settings-privacy",
        "settings-encryption",
        "settings-search",
        "settings-scope",
    ] {
        assert!(exists(cx, id), "{id} is in the account settings");
    }
    for id in ["settings-appearance", "settings-keyboard", "settings-help"] {
        assert!(!exists(cx, id), "{id} belongs to the app settings");
    }
}

#[gpui::test]
fn the_app_dialog_lists_the_app_pages(cx: &mut TestAppContext) {
    let (_store, cx) = open(cx, "app", AppState::default(), Page::Appearance);
    for id in [
        "settings-appearance",
        "settings-preferences",
        "settings-keyboard",
        "settings-search",
        "settings-help",
    ] {
        assert!(exists(cx, id), "{id} is in the app settings");
    }
    assert!(!exists(cx, "settings-privacy"));
}

fn checked(cx: &mut VisualTestContext, id: &'static str) -> Option<bool> {
    cx.update(|window, _| window.find(id).checked())
}

#[gpui::test]
fn the_privacy_switches_follow_the_snapshot(cx: &mut TestAppContext) {
    let mut state = AppState::default();
    state.settings.values.notifications.send_read_receipts = false;
    state
        .settings
        .values
        .notifications
        .send_typing_notifications = true;
    state.settings.values.display.url_previews_enabled = true;
    state.settings.values.display.encrypted_url_previews_enabled = false;
    let (_store, cx) = open(cx, "privacy", state, Page::Privacy);
    assert_eq!(checked(cx, "send-receipts"), Some(false));
    assert_eq!(checked(cx, "send-typing"), Some(true));
    assert_eq!(checked(cx, "url-previews"), Some(true));
    assert_eq!(checked(cx, "url-previews-encrypted"), Some(false));
}

#[gpui::test]
fn a_switch_flipped_without_core_confirming_does_not_stay_flipped(cx: &mut TestAppContext) {
    let mut state = AppState::default();
    state.settings.values.notifications.send_read_receipts = true;
    let (_store, cx) = open(cx, "unconfirmed", state, Page::Privacy);
    assert_eq!(checked(cx, "send-receipts"), Some(true));
    // The click asks Core; with no Core confirmation the next frame still shows
    // Core's value.
    cx.update(|window, cx| window.click("send-receipts", cx));
    for _ in 0..3 {
        cx.run_until_parked();
        cx.update(|window, cx| {
            window.draw(cx).clear(cx);
        });
    }
    assert_eq!(checked(cx, "send-receipts"), Some(true));
}

#[gpui::test]
fn the_notification_switches_follow_the_snapshot(cx: &mut TestAppContext) {
    let mut state = AppState::default();
    let n = &mut state.settings.values.notifications;
    n.desktop_notifications = true;
    n.message_previews = false;
    n.sound = false;
    n.badges = true;
    let (_store, cx) = open(cx, "notify", state, Page::Notifications);
    assert_eq!(checked(cx, "notify-desktop"), Some(true));
    assert_eq!(checked(cx, "notify-previews"), Some(false));
    assert_eq!(checked(cx, "notify-sound"), Some(false));
    assert_eq!(checked(cx, "notify-badge"), Some(true));
}

#[gpui::test]
fn unknown_system_permission_needs_no_action(cx: &mut TestAppContext) {
    let (_, cx) = open(cx, "permission", AppState::default(), Page::Notifications);
    assert!(!exists(cx, "notify-permission"));
}

#[gpui::test]
fn a_sink_secret_never_shows_in_the_command_text(_cx: &mut TestAppContext) {
    let command = CoreCommand::App(AppCommand::SetNotificationDeliverySecret {
        request_id: RequestId {
            connection_id: RuntimeConnectionId(1),
            sequence: 1,
        },
        sink_id: "sink".into(),
        secret: AuthSecret::new(String::from("hunter2-example-secret")),
    });
    let shown = format!("{command:?}");
    assert!(!shown.contains("hunter2"), "{shown}");
}

#[gpui::test]
fn the_help_copy_button_writes_only_the_repository_address(cx: &mut TestAppContext) {
    let (_store, cx) = open(cx, "help", AppState::default(), Page::Help);
    cx.update(|window, cx| window.click("help-copy-url", cx));
    cx.run_until_parked();
    let copied = cx.read_from_clipboard().and_then(|item| item.text());
    assert_eq!(
        copied.as_deref(),
        Some("https://github.com/shinaoka/koushi-matrix")
    );
}

#[gpui::test]
fn emoji_picker_renders_saved_sizes_and_reflows_the_open_grid(cx: &mut TestAppContext) {
    use gpui_kit::{px, size};
    use koushi_gpui_client::emoji_picker::{PickedEmoji, emoji_picker};
    use std::{cell::RefCell, rc::Rc};

    struct Picker(Entity<Store>, Rc<RefCell<Option<PickedEmoji>>>);
    impl Render for Picker {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            let picked = self.1.clone();
            emoji_picker("test-picker", self.0.clone(), move |emoji, _, _| {
                *picked.borrow_mut() = Some(emoji);
            })
        }
    }

    cx.update(gpui_kit::init);
    cx.executor().allow_parking();
    let dir = std::env::temp_dir().join(format!("koushi-gpui-picker-{}", std::process::id()));
    let (bridge, _) = Bridge::start(dir).unwrap();
    let (tx, rx) = futures::channel::mpsc::unbounded();
    let store = cx.new(|cx| Store::new(bridge, rx, cx));
    let picked = Rc::new(RefCell::new(None));
    let (_, cx) = cx.add_window_view(|window, cx| {
        let view = cx.new(|_| Picker(store, picked.clone()));
        Root::new(view, window, cx)
    });
    cx.simulate_resize(size(px(900.), px(780.)));
    for (saved, width, height, row_end, next_row) in [
        (None, 284., 340., "emoji-7", "emoji-8"),
        (Some([360, 460]), 360., 460., "emoji-9", "emoji-10"),
        (Some([u16::MAX, 1]), 640., 240., "emoji-18", "emoji-19"),
    ] {
        let mut state = AppState::default();
        state.settings.values.window.emoji_picker_size = saved;
        tx.unbounded_send(BridgeMsg::State(state.into())).unwrap();
        settle(cx);
        assert_eq!(
            cx.debug_bounds("emoji-picker").unwrap().size,
            size(px(width), px(height))
        );
        let mut row_y = |id| cx.debug_bounds(id).unwrap().top();
        assert_eq!(row_y("emoji-0"), row_y(row_end));
        assert!(row_y(next_row) > row_y("emoji-0"));
    }

    // The first cell of row two is index 19 at the last width, not index 8.
    cx.simulate_keystrokes("down enter");
    let keyboard_pick = picked.borrow_mut().take().expect("keyboard pick");
    let cell = cx.debug_bounds("emoji-19").unwrap().center();
    cx.simulate_click(cell, Default::default());
    assert_eq!(*picked.borrow(), Some(keyboard_pick));

    // Resizing the viewport reflows the existing picker without another snapshot.
    cx.simulate_resize(size(px(344.), px(260.)));
    settle(cx);
    assert_eq!(
        cx.debug_bounds("emoji-picker").unwrap().size,
        size(px(304.), px(220.))
    );
    let mut row_y = |id| cx.debug_bounds(id).unwrap().top();
    assert_eq!(row_y("emoji-8"), row_y("emoji-0"));
    assert!(row_y("emoji-9") > row_y("emoji-0"));
    cx.simulate_keystrokes("up enter");
    let keyboard_pick = picked
        .borrow_mut()
        .take()
        .expect("keyboard pick after resize");
    let cell = cx.debug_bounds("emoji-10").unwrap().center();
    cx.simulate_click(cell, Default::default());
    assert_eq!(*picked.borrow(), Some(keyboard_pick));
}

#[gpui::test]
fn the_display_picker_size_control_dispatches_preset_and_reset(cx: &mut TestAppContext) {
    use std::time::{Duration, Instant};

    let mut state = AppState::default();
    state.settings.values.window.close_to_tray = true;
    state.settings.values.window.emoji_picker_size = Some([480, 420]);
    let (store, cx) = open(cx, "picker-size", state, Page::Preferences);
    assert!(cx.debug_bounds("emoji-picker-size-custom").is_some());
    for (id, size) in [
        ("emoji-picker-size-2", Some([360, 460])),
        ("emoji-picker-size-0", None),
    ] {
        cx.update(|window, cx| window.click(id, cx));
        let deadline = Instant::now() + Duration::from_secs(2);
        loop {
            let saved = cx.read(|cx| store.read(cx).bridge().snapshot().settings.values.window);
            if saved.emoji_picker_size == size && saved.close_to_tray {
                break;
            }
            assert!(Instant::now() < deadline, "{id}: Core retained {saved:?}");
            std::thread::sleep(Duration::from_millis(5));
        }
    }
}

fn settle(cx: &mut VisualTestContext) {
    for _ in 0..4 {
        cx.run_until_parked();
        cx.update(|window, cx| {
            window.draw(cx).clear(cx);
        });
    }
}

fn density_selected(cx: &mut VisualTestContext) -> [Option<bool>; 3] {
    cx.update(|window, _| {
        [
            window.find("density-0").selected(),
            window.find("density-1").selected(),
            window.find("density-2").selected(),
        ]
    })
}

fn wait_for_density(cx: &mut VisualTestContext, store: &Entity<Store>, expected: DisplayDensity) {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    loop {
        cx.run_until_parked();
        cx.update(|window, cx| {
            window.draw(cx).clear(cx);
        });
        let got = cx.read(|cx| store.read(cx).state().settings.values.appearance.density);
        if got == expected {
            return;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "density stayed {got:?}, expected {expected:?}"
        );
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
}

fn open_density_dialog<'a>(
    cx: &'a mut TestAppContext,
    dir: &std::path::Path,
) -> (Entity<Store>, &'a mut VisualTestContext) {
    let (bridge, rx) = Bridge::start(dir.to_path_buf()).unwrap();
    let store = cx.new(|cx| Store::new(bridge, rx, cx));
    let (_root, vcx) = cx.add_window_view(|window, cx| {
        let view = cx.new(|_| Empty);
        Root::new(view, window, cx)
    });
    let shared = store.clone();
    vcx.update(|window, cx| SettingsDialog::open_page(shared, Page::Appearance, window, cx));
    settle(vcx);
    (store, vcx)
}

/// #2891: a fresh profile starts Compact, every explicit choice selects and
/// survives a restart, and a saved profile without a density loads Compact.
#[gpui::test]
fn compact_is_selected_on_first_launch_and_choice_survives_restart(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    cx.executor().allow_parking();
    let dir = std::env::temp_dir().join(format!("koushi-gpui-density-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);

    {
        let (store, vcx) = open_density_dialog(cx, &dir);
        assert_eq!(
            density_selected(vcx),
            [Some(true), Some(false), Some(false)],
            "a fresh profile opens with Compact selected"
        );
        for (id, density, expected) in [
            (
                "density-1",
                DisplayDensity::Default,
                [Some(false), Some(true), Some(false)],
            ),
            (
                "density-2",
                DisplayDensity::Comfortable,
                [Some(false), Some(false), Some(true)],
            ),
            (
                "density-0",
                DisplayDensity::Compact,
                [Some(true), Some(false), Some(false)],
            ),
            (
                "density-1",
                DisplayDensity::Default,
                [Some(false), Some(true), Some(false)],
            ),
        ] {
            vcx.update(|window, cx| window.click(id, cx));
            wait_for_density(vcx, &store, density);
            settle(vcx);
            assert_eq!(density_selected(vcx), expected, "{id}");
        }
        vcx.update(|_, cx| store.update(cx, |store, _| store.shutdown()));
        vcx.update(|window, _| window.remove_window());
    }

    {
        let (store, vcx) = open_density_dialog(cx, &dir);
        assert_eq!(
            vcx.read(|cx| store.read(cx).state().settings.values.appearance.density),
            DisplayDensity::Default
        );
        assert_eq!(
            density_selected(vcx),
            [Some(false), Some(true), Some(false)],
            "a restart restores the chosen Default density"
        );
        vcx.update(|window, cx| window.click("density-2", cx));
        wait_for_density(vcx, &store, DisplayDensity::Comfortable);
        settle(vcx);
        assert_eq!(
            density_selected(vcx),
            [Some(false), Some(false), Some(true)],
            "choosing Comfortable after restart selects it"
        );
        vcx.update(|_, cx| store.update(cx, |store, _| store.shutdown()));
        vcx.update(|window, _| window.remove_window());
    }

    {
        let (store, vcx) = open_density_dialog(cx, &dir);
        assert_eq!(
            vcx.read(|cx| store.read(cx).state().settings.values.appearance.density),
            DisplayDensity::Comfortable
        );
        assert_eq!(
            density_selected(vcx),
            [Some(false), Some(false), Some(true)],
            "a restart restores the chosen Comfortable density"
        );
    }
}

#[gpui::test]
fn saved_profile_without_density_loads_compact(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    cx.executor().allow_parking();
    let dir = std::env::temp_dir().join(format!(
        "koushi-gpui-density-missing-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("settings")).unwrap();
    std::fs::write(
        dir.join("settings/settings.json"),
        r#"{"schema_version": 6, "appearance": {"theme": "dark"}}"#,
    )
    .unwrap();

    let (_store, vcx) = open_density_dialog(cx, &dir);
    assert_eq!(
        density_selected(vcx),
        [Some(true), Some(false), Some(false)],
        "a saved profile without a density selects Compact"
    );
}

#[gpui::test]
fn the_sink_editor_shows_core_s_preview(cx: &mut TestAppContext) {
    let (_store, cx) = open(cx, "preview", AppState::default(), Page::Notifications);
    cx.update(|window, cx| window.click("notifications-tab-1", cx));
    settle(cx);
    cx.update(|window, cx| window.click("sink-add", cx));
    settle(cx);
    cx.update(|window, cx| window.click(("sink-kind", 0usize), cx));
    settle(cx);
    assert!(exists(cx, "sink-preview"), "the editor shows a preview");
}

/// A settings dialog on a new destination of the `kind`-th service, with the
/// way to answer for Core.
fn new_sink_editor<'a>(
    cx: &'a mut TestAppContext,
    tag: &'static str,
    kind: usize,
) -> (
    Entity<Store>,
    futures::channel::mpsc::UnboundedSender<BridgeMsg>,
    &'a mut VisualTestContext,
) {
    cx.update(gpui_kit::init);
    cx.executor().allow_parking();
    let dir =
        std::env::temp_dir().join(format!("koushi-gpui-settings-{tag}-{}", std::process::id()));
    let (bridge, rx) = Bridge::start(dir).unwrap();
    drop(rx);
    let (tx, msgs) = futures::channel::mpsc::unbounded();
    tx.unbounded_send(BridgeMsg::State(Arc::new(AppState::default())))
        .unwrap();
    let store = cx.new(|cx| Store::new(bridge, msgs, cx));
    let (_root, cx) = cx.add_window_view(|window, cx| {
        let view = cx.new(|_| Empty);
        Root::new(view, window, cx)
    });
    let shared = store.clone();
    cx.update(|window, cx| SettingsDialog::open_page(shared, Page::Notifications, window, cx));
    settle(cx);
    cx.update(|window, cx| window.click("notifications-tab-1", cx));
    settle(cx);
    cx.update(|window, cx| window.click("sink-add", cx));
    settle(cx);
    cx.update(|window, cx| window.click(("sink-kind", kind), cx));
    settle(cx);
    (store, tx, cx)
}

#[gpui::test]
fn the_advanced_part_holds_the_endpoint(cx: &mut TestAppContext) {
    let (_store, _tx, cx) = new_sink_editor(cx, "advanced", 0);
    assert!(!exists(cx, "sink-endpoint"));
    cx.update(|window, cx| window.click("sink-advanced", cx));
    settle(cx);
    assert!(exists(cx, "sink-endpoint"));
}

#[gpui::test]
fn the_encryption_page_shows_secure_backup_gate_status_and_failure_details(
    cx: &mut TestAppContext,
) {
    let mut state = AppState::default();
    state.session = SessionState::Ready(SessionInfo {
        homeserver: "https://example.invalid".into(),
        user_id: "@member:example.invalid".into(),
        device_id: "DEVICE".into(),
        authentication_method: SessionAuthenticationMethod::Unknown,
    });
    state.secure_backup_gate = SecureBackupGateState::DegradedRetrying {
        failure: SecureBackupGateFailureKind::Timeout,
        detail: Some(SecureBackupFailureDetail {
            stage: SecureBackupFailureStage::InspectionDeadline,
            transport: SecureBackupFailureTransport::Timeout,
            http_status: None,
            matrix_error_kind: None,
            retryable: true,
        }),
    };
    let (_store, cx) = open(cx, "backup-gate-status", state, Page::Encryption);
    assert!(exists(cx, "secure-backup-gate-status"));
    let shown: Vec<String> = cx.update(|window, _| {
        texts(window)
            .iter()
            .map(|line| line.text().to_string())
            .collect()
    });
    for id in [
        "gate.secureBackupRetrying",
        "gate.secureBackupRuntimeDegraded",
        "gate.secureBackupDetailTimeout",
        "gate.secureBackupActionRetry",
    ] {
        assert!(painted(&shown, id), "{id}: {shown:?}");
    }
}

#[gpui::test]
fn the_sessions_page_renders_not_checked_server_hint_backup_not_ready_and_runtime_warnings(
    cx: &mut TestAppContext,
) {
    use koushi_gpui_bridge::state::{
        AccountManagementUrl, CurrentDeviceTrustState, CurrentSessionBackupState,
        CurrentSessionStatusDetails, CurrentSessionStatusFailureKind, CurrentSessionStatusState,
        CurrentSessionSyncState, OwnIdentityVerification,
    };

    let mut state = AppState::default();
    state.session = SessionState::Ready(SessionInfo {
        homeserver: "https://example.invalid".into(),
        user_id: "@member:example.invalid".into(),
        device_id: "DEVICE".into(),
        authentication_method: SessionAuthenticationMethod::OAuth,
    });
    state.account_management_url = Some(AccountManagementUrl::from_validated(
        "https://account.example.invalid/devices".into(),
    ));
    state.secure_backup_gate = SecureBackupGateState::BlockedFailed {
        failure: SecureBackupGateFailureKind::Timeout,
        detail: None,
    };
    state.current_session_status = CurrentSessionStatusState::Failed {
        request_id: 3,
        kind: CurrentSessionStatusFailureKind::TimedOut,
        checked_at_ms: 0,
        last_known_details: Some(CurrentSessionStatusDetails {
            device_display_name: None,
            device_id: "DEVICE".into(),
            authentication_method: SessionAuthenticationMethod::OAuth,
            verification: CurrentDeviceTrustState::Verified,
            is_cross_signed_by_owner: true,
            own_identity_verification: OwnIdentityVerification::Verified,
            key_backup: CurrentSessionBackupState::Ready,
            sync_state: CurrentSessionSyncState::Running,
            checked_at_ms: 0,
        }),
        consecutive_failures: 1,
    };

    let (_store, cx) = open(cx, "sessions-area3", state, Page::Sessions);
    assert!(exists(cx, "session-runtime-warnings"));
    let shown: Vec<String> = cx.update(|window, _| {
        texts(window)
            .iter()
            .map(|line| line.text().to_string())
            .collect()
    });
    for id in [
        "ownSessions.notChecked",
        "ownSessions.signOutHint",
        "sessionStatus.backupNotReady",
        "sessionStatus.runtimeWarnings",
        "sessionStatus.runtimeAlertSecureBackup",
        "sessionStatus.connectionUnavailable",
    ] {
        assert!(painted(&shown, id), "{id}: {shown:?}");
    }
    assert!(!painted(&shown, "ownSessions.none"), "{shown:?}");
    assert!(!painted(&shown, "sessionStatus.backupReady"), "{shown:?}");
}

/// #2894: the sync warning offers a retry exactly when Core does, and neither
/// button offers a restart that a new sign-in must replace.
#[gpui::test]
fn the_sync_warning_offers_a_retry_that_restarts_sync(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    // Core wakes tasks from threads of its own.
    cx.executor().allow_parking();
    let reconnecting = |reason: &str| SyncState::Reconnecting {
        reason: reason.into(),
    };
    let failed = |reason: &str| SyncState::Failed {
        reason: reason.into(),
    };
    for (tag, sync, reason, retry, restart) in [
        (
            "sync-offline",
            reconnecting("network_offline"),
            "sync.reasonNetworkOffline",
            false,
            true,
        ),
        (
            "sync-stalled",
            reconnecting("sync_stalled"),
            "sync.reasonStalled",
            true,
            true,
        ),
        (
            "sync-failed",
            failed("sync_failed_internal"),
            "sync.reasonInternal",
            true,
            true,
        ),
        (
            "sync-auth",
            failed("sync_failed_auth"),
            "sync.reasonAuth",
            false,
            false,
        ),
    ] {
        let mut state = AppState::default();
        state.session = SessionState::Ready(SessionInfo {
            homeserver: "https://example.invalid".into(),
            user_id: "@member:example.invalid".into(),
            device_id: "DEVICE".into(),
            authentication_method: SessionAuthenticationMethod::Password,
        });
        state.sync = sync;
        let dir =
            std::env::temp_dir().join(format!("koushi-gpui-settings-{tag}-{}", std::process::id()));
        let (bridge, rx) = Bridge::start(dir).unwrap();
        drop(rx);
        let msgs = futures::stream::iter(vec![BridgeMsg::State(Arc::new(state))]);
        let store = cx.new(|cx| Store::new(bridge, msgs, cx));
        // The page without its dialog, which would scroll the warning away.
        let (_root, cx) = cx.add_window_view(|window, cx| {
            let view = cx.new(|cx| {
                koushi_gpui_client::settings::SessionsPage::new(store.clone(), window, cx)
            });
            Root::new(view, window, cx)
        });
        cx.simulate_resize(gpui_kit::size(gpui_kit::px(900.), gpui_kit::px(1600.)));
        settle(cx);
        let shown: Vec<String> = cx.update(|window, _| {
            texts(window)
                .iter()
                .map(|line| line.text().to_string())
                .collect()
        });
        let reason = t(reason);
        assert!(
            shown.iter().any(|line| line.contains(reason.as_ref())),
            "{tag}: {shown:?}"
        );
        assert_eq!(exists(cx, "runtime-alert-retry-sync"), retry, "{tag}");
        assert_eq!(exists(cx, "restart-sync"), restart, "{tag}");
        if !retry {
            continue;
        }
        store.update(cx, |store, _| store.clear_dispatched_commands());
        cx.update(|window, cx| window.click("runtime-alert-retry-sync", cx));
        cx.run_until_parked();
        let commands = store.read_with(cx, |store, _| store.dispatched_commands().to_vec());
        assert!(
            matches!(
                commands.as_slice(),
                [DispatchedCommand::Other(command)] if command.starts_with("Sync(Restart")
            ),
            "{tag}: {commands:?}"
        );
    }
}

#[gpui::test]
fn a_healthy_session_with_checking_backup_gate_shows_no_warning_or_not_ready(
    cx: &mut TestAppContext,
) {
    use koushi_gpui_bridge::state::{
        CurrentDeviceTrustState, CurrentSessionBackupState, CurrentSessionStatusDetails,
        CurrentSessionStatusState, CurrentSessionSyncState, OwnIdentityVerification,
    };

    let mut state = AppState::default();
    state.session = SessionState::Ready(SessionInfo {
        homeserver: "https://example.invalid".into(),
        user_id: "@member:example.invalid".into(),
        device_id: "DEVICE".into(),
        authentication_method: SessionAuthenticationMethod::Password,
    });
    state.secure_backup_gate = SecureBackupGateState::Checking;
    state.current_session_status = CurrentSessionStatusState::Ready {
        request_id: 1,
        details: CurrentSessionStatusDetails {
            device_display_name: None,
            device_id: "DEVICE".into(),
            authentication_method: SessionAuthenticationMethod::Password,
            verification: CurrentDeviceTrustState::Verified,
            is_cross_signed_by_owner: true,
            own_identity_verification: OwnIdentityVerification::Verified,
            key_backup: CurrentSessionBackupState::Ready,
            sync_state: CurrentSessionSyncState::Running,
            checked_at_ms: 0,
        },
    };

    let (_store, cx) = open(cx, "checking-sessions", state.clone(), Page::Sessions);
    assert!(!exists(cx, "session-runtime-warnings"));
    let shown: Vec<String> = cx.update(|window, _| {
        texts(window)
            .iter()
            .map(|line| line.text().to_string())
            .collect()
    });
    assert!(painted(&shown, "sessionStatus.backupReady"), "{shown:?}");
    assert!(
        !painted(&shown, "sessionStatus.backupNotReady"),
        "{shown:?}"
    );
    assert!(
        !painted(&shown, "sessionStatus.runtimeWarnings"),
        "{shown:?}"
    );
    assert!(
        !painted(&shown, "sessionStatus.runtimeAlertSecureBackup"),
        "{shown:?}"
    );

    let (_store, cx) = open(cx, "checking-encryption", state, Page::Encryption);
    let shown: Vec<String> = cx.update(|window, _| {
        texts(window)
            .iter()
            .map(|line| line.text().to_string())
            .collect()
    });
    assert!(painted(&shown, "sessionStatus.backupReady"), "{shown:?}");
    assert!(
        !painted(&shown, "sessionStatus.backupNotReady"),
        "{shown:?}"
    );
    assert!(
        !painted(&shown, "settings.recoveryKeyGateBlocks"),
        "{shown:?}"
    );
}

fn next_bridge_failure(
    rx: &mut futures::channel::mpsc::UnboundedReceiver<BridgeMsg>,
    timeout: std::time::Duration,
) -> Option<RequestId> {
    let deadline = std::time::Instant::now() + timeout;
    loop {
        while let Ok(msg) = rx.try_recv() {
            if let BridgeMsg::Failed { request_id, .. } = msg {
                return Some(request_id);
            }
        }
        if std::time::Instant::now() >= deadline {
            return None;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
}

#[gpui::test]
fn the_runtime_warning_backup_retry_button_disables_while_retrying(cx: &mut TestAppContext) {
    let mut state = AppState::default();
    state.session = SessionState::Ready(SessionInfo {
        homeserver: "https://example.invalid".into(),
        user_id: "@member:example.invalid".into(),
        device_id: "DEVICE".into(),
        authentication_method: SessionAuthenticationMethod::Password,
    });
    state.secure_backup_gate = SecureBackupGateState::BlockedFailed {
        failure: SecureBackupGateFailureKind::Timeout,
        detail: None,
    };

    cx.update(gpui_kit::init);
    cx.executor().allow_parking();
    let dir = std::env::temp_dir().join(format!(
        "koushi-gpui-settings-retry-disabled-{}",
        std::process::id()
    ));
    let (bridge, mut bridge_rx) = Bridge::start(dir).unwrap();
    let (tx, msgs) = futures::channel::mpsc::unbounded();
    tx.unbounded_send(BridgeMsg::State(Arc::new(state)))
        .unwrap();
    let store = cx.new(|cx| Store::new(bridge, msgs, cx));
    let (_root, cx) = cx.add_window_view(|window, cx| {
        let view =
            cx.new(|cx| koushi_gpui_client::settings::SessionsPage::new(store.clone(), window, cx));
        Root::new(view, window, cx)
    });
    cx.simulate_resize(gpui_kit::size(gpui_kit::px(900.), gpui_kit::px(1600.)));
    settle(cx);

    assert!(exists(cx, "runtime-alert-retry-secure-backup"));
    cx.update(|window, cx| window.click("runtime-alert-retry-secure-backup", cx));
    settle(cx);
    let first = next_bridge_failure(&mut bridge_rx, std::time::Duration::from_secs(2))
        .expect("first retry click dispatches RetrySecureBackupInspection");

    // While the retry is still running, the button is disabled so a second
    // click does not dispatch another inspection command.
    cx.update(|window, cx| window.click("runtime-alert-retry-secure-backup", cx));
    settle(cx);
    assert_eq!(
        next_bridge_failure(&mut bridge_rx, std::time::Duration::from_millis(150)),
        None,
        "second click while retrying must be ignored (first request was {first:?})"
    );
}

#[gpui::test]
fn the_sign_out_dialog_reveals_password_field_after_forbidden_on_no_password_session(
    cx: &mut TestAppContext,
) {
    use koushi_gpui_bridge::state::{
        AccountManagementOperation, AccountManagementState, AuthFailureKind, DeviceTrustLevel,
        DeviceTrustSummary, OtherSessionsSignOutAuth, OtherSessionsSignOutCapability,
    };

    let mut state = AppState::default();
    state.session = SessionState::Ready(SessionInfo {
        homeserver: "https://example.invalid".into(),
        user_id: "@member:example.invalid".into(),
        device_id: "CURRENT".into(),
        authentication_method: SessionAuthenticationMethod::Sso,
    });
    state
        .account_management_capabilities
        .sign_out_other_sessions = OtherSessionsSignOutCapability::Enabled {
        auth: OtherSessionsSignOutAuth::NoPassword,
    };
    state.e2ee_trust.devices = vec![
        DeviceTrustSummary {
            user_id: "@member:example.invalid".into(),
            device_id: "CURRENT".into(),
            trust_level: DeviceTrustLevel::Verified,
            display_name: Some("This desktop".into()),
            last_seen_ts: None,
            is_current: true,
        },
        DeviceTrustSummary {
            user_id: "@member:example.invalid".into(),
            device_id: "OTHER1".into(),
            trust_level: DeviceTrustLevel::Unverified,
            display_name: Some("Old phone".into()),
            last_seen_ts: None,
            is_current: false,
        },
    ];

    cx.update(gpui_kit::init);
    cx.executor().allow_parking();
    let dir = std::env::temp_dir().join(format!(
        "koushi-gpui-settings-signout-pwd-{}",
        std::process::id()
    ));
    let (bridge, mut bridge_rx) = Bridge::start(dir).unwrap();
    let (tx, msgs) = futures::channel::mpsc::unbounded();
    tx.unbounded_send(BridgeMsg::State(Arc::new(state.clone())))
        .unwrap();
    let store = cx.new(|cx| Store::new(bridge, msgs, cx));
    let (_root, cx) = cx.add_window_view(|window, cx| {
        let view =
            cx.new(|cx| koushi_gpui_client::settings::SessionsPage::new(store.clone(), window, cx));
        Root::new(view, window, cx)
    });
    cx.simulate_resize(gpui_kit::size(gpui_kit::px(900.), gpui_kit::px(1600.)));
    settle(cx);

    cx.update(|window, cx| window.click(("sign-out-session", 0usize), cx));
    settle(cx);
    assert!(exists(cx, "sign-out-confirm"));
    assert!(
        !exists(cx, "sign-out-password-field"),
        "password field must stay hidden before Forbidden"
    );
    let before: Vec<String> = cx.update(|window, _| {
        texts(window)
            .iter()
            .map(|line| line.text().to_string())
            .collect()
    });
    assert!(
        painted(&before, "ownSessions.signOutNoPassword"),
        "{before:?}"
    );

    // Submit the password-less sign-out request, then deliver the server's
    // Forbidden challenge (#2634).
    cx.update(|window, cx| window.click("sign-out-confirm", cx));
    settle(cx);
    let first_attempt = next_bridge_failure(&mut bridge_rx, std::time::Duration::from_secs(2))
        .expect("initial password-less sign-out dispatches to Core");

    state.account_management = AccountManagementState::Failed {
        request_id: 10,
        operation: AccountManagementOperation::SignOutOtherSessions,
        kind: AuthFailureKind::Forbidden,
    };
    tx.unbounded_send(BridgeMsg::State(Arc::new(state.clone())))
        .unwrap();
    settle(cx);

    assert!(
        exists(cx, "sign-out-password-field"),
        "password field must appear after Forbidden"
    );
    assert!(exists(cx, "sign-out-password-input"));
    let shown: Vec<String> = cx.update(|window, _| {
        texts(window)
            .iter()
            .map(|line| line.text().to_string())
            .collect()
    });
    assert!(
        painted(&shown, "ownSessions.signOutPasswordRequired"),
        "{shown:?}"
    );
    assert!(painted(&shown, "ownSessions.signOutPassword"), "{shown:?}");
    assert!(
        !painted(&shown, "ownSessions.signOutNoPassword"),
        "{shown:?}"
    );
    assert!(
        !painted(&shown, "ownSessions.signOutWrongPassword"),
        "{shown:?}"
    );

    // Clicking Confirm with an empty password must not submit a retry.
    cx.update(|window, cx| window.click("sign-out-confirm", cx));
    settle(cx);
    assert_eq!(
        next_bridge_failure(&mut bridge_rx, std::time::Duration::from_millis(150)),
        None,
        "empty password must not dispatch a retry"
    );

    // Typing a password enables Confirm and dispatches the retry carrying it.
    cx.update(|window, cx| window.click("sign-out-password-input", cx));
    settle(cx);
    cx.simulate_input("synthetic-retry-password");
    settle(cx);
    cx.update(|window, cx| window.click("sign-out-confirm", cx));
    settle(cx);
    let retry_attempt = next_bridge_failure(&mut bridge_rx, std::time::Duration::from_secs(2))
        .expect("retry with password dispatches to Core");
    assert!(
        retry_attempt.sequence > first_attempt.sequence,
        "retry request id must advance past initial attempt"
    );

    // A second Forbidden now reports wrong password because the retry carried one.
    state.account_management = AccountManagementState::Failed {
        request_id: 11,
        operation: AccountManagementOperation::SignOutOtherSessions,
        kind: AuthFailureKind::Forbidden,
    };
    tx.unbounded_send(BridgeMsg::State(Arc::new(state)))
        .unwrap();
    settle(cx);
    let after_retry: Vec<String> = cx.update(|window, _| {
        texts(window)
            .iter()
            .map(|line| line.text().to_string())
            .collect()
    });
    assert!(
        painted(&after_retry, "ownSessions.signOutWrongPassword"),
        "{after_retry:?}"
    );
    assert!(
        !painted(&after_retry, "ownSessions.signOutPasswordRequired"),
        "{after_retry:?}"
    );
}

#[gpui::test]
fn the_encryption_page_renders_backup_not_ready_gate_blocks_saved_key_and_unknown_reset_auth(
    cx: &mut TestAppContext,
) {
    use koushi_gpui_bridge::state::{
        CurrentDeviceTrustState, CurrentSessionBackupState, CurrentSessionStatusDetails,
        CurrentSessionStatusState, CurrentSessionSyncState, IdentityResetAuthType,
        IdentityResetState, OwnIdentityVerification, RecoveryKeyDeliveryState, RecoveryKeyMaterial,
        SecureBackupSetupState,
    };

    let mut state = AppState::default();
    state.session = SessionState::Ready(SessionInfo {
        homeserver: "https://example.invalid".into(),
        user_id: "@member:example.invalid".into(),
        device_id: "DEVICE".into(),
        authentication_method: SessionAuthenticationMethod::Password,
    });
    state.current_session_status = CurrentSessionStatusState::Ready {
        request_id: 1,
        details: CurrentSessionStatusDetails {
            device_display_name: None,
            device_id: "DEVICE".into(),
            authentication_method: SessionAuthenticationMethod::Password,
            verification: CurrentDeviceTrustState::Verified,
            is_cross_signed_by_owner: true,
            own_identity_verification: OwnIdentityVerification::Verified,
            key_backup: CurrentSessionBackupState::Ready,
            sync_state: CurrentSessionSyncState::Running,
            checked_at_ms: 0,
        },
    };
    state.secure_backup_gate = SecureBackupGateState::BlockedFailed {
        failure: SecureBackupGateFailureKind::ServerResponse,
        detail: None,
    };
    state.e2ee_trust.identity_reset = IdentityResetState::AwaitingAuth {
        request_id: 5,
        auth_type: IdentityResetAuthType::Unknown,
        approval_url: None,
    };
    let (_store, cx) = open(
        cx,
        "encryption-area3-blocked",
        state.clone(),
        Page::Encryption,
    );
    assert!(!exists(cx, "identity-reset-continue"));
    assert!(exists(cx, "identity-reset-cancel"));
    let shown: Vec<String> = cx.update(|window, _| {
        texts(window)
            .iter()
            .map(|line| line.text().to_string())
            .collect()
    });
    for id in [
        "sessionStatus.backupNotReady",
        "settings.recoveryKeyGateBlocks",
        "trust.identityResetAuthUnknown",
    ] {
        assert!(painted(&shown, id), "{id}: {shown:?}");
    }

    state.e2ee_trust.key_management.secure_backup_setup =
        SecureBackupSetupState::RecoveryKeyReady {
            request_id: 9,
            recovery_key: RecoveryKeyMaterial::new("synthetic-recovery-key"),
            delivery: RecoveryKeyDeliveryState::Written,
            confirmation_failed: false,
        };
    let (_store, cx) = open(cx, "encryption-area3-saved", state, Page::Encryption);
    let shown: Vec<String> = cx.update(|window, _| {
        texts(window)
            .iter()
            .map(|line| line.text().to_string())
            .collect()
    });
    assert!(painted(&shown, "settings.recoveryKeySaved"), "{shown:?}");
}
