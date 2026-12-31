//! Headless tests guarding Area 9 of the GPUI message-catalogue audit (#2664):
//! account-tab invite tooltip, sign-out-and-remove flow & confirmation details,
//! account-deactivated status, registered-email disclosure, room image-pack
//! state key & `PackAlreadyExists`, composer drop overlay / attachment fallback /
//! mention section headings & loading, emoji-picker live resize / clip notice /
//! save failure, diagnostics saving status, and pending event-navigation notice.

extern crate gpui_kit as gpui;

use std::{
    path::PathBuf,
    sync::{
        Arc, Mutex,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};

use futures::channel::mpsc;
use gpui_kit::test::{TestQueryExt as _, TestWindowExt as _};
use gpui_kit::{
    AppContext as _, Bounds, Context, Entity, ExternalPaths, FileDropEvent, InputEvent as _,
    IntoElement, Modifiers, MouseButton, ParentElement as _, Render, Role, Styled as _,
    TestAppContext, VisualTestContext, Window, WindowBounds, WindowOptions,
    base::test_support::texts, component::Root, div, point, px, size,
};
use koushi_gpui_bridge::{
    Bridge, BridgeMsg,
    accounts::{
        AccountTabId, AccountTabStatus, AccountTabSummary, AccountTabsSnapshot, Accounts,
        AccountsMsg, Credentials,
    },
    protocol::{
        AccountEvent, AccountKey, AppCommand, CoreCommand, CoreEvent, CoreFailure, RequestId,
        TimelineKey,
    },
    state::{
        AccountManagementOperation, AccountManagementState, AccountNotificationsSnapshot, AppState,
        EventNavigationSource, EventNavigationState, ImagePacksFailureKind, ImagePacksLoadState,
        ImagePacksOperation, ImagePacksOperationState, LocaleSettings, MentionCandidate,
        MentionCandidateMembership, MentionCandidatesCompleteness, MentionCandidatesTarget,
        MentionSurface, NotificationCategoryState, NotificationCategoryStates,
        NotificationEmailAddress, NotificationEmailManagement, RoomMentionPermission, RoomSummary,
        ServerEmailDelivery, StagedUploadItem,
    },
};
use koushi_gpui_client::{
    accounts::AccountTabs,
    app::KoushiApp,
    composer::Composer,
    diagnostics,
    emoji_picker::{KEYBOARD_RESIZE_COMMIT_MS, emoji_picker},
    i18n::{self, t, tf, tf_in},
    settings::{self, Page, SettingsDialog},
    shell::{Shell, TestTabAction},
    shortcuts,
    store::Store,
};

static LOCALE_LOCK: Mutex<()> = Mutex::new(());
static NEXT_CASE: AtomicUsize = AtomicUsize::new(1);

const LOCALES: [&str; 5] = ["en", "ja", "ko", "zh-Hans", "zh-Hant"];

const AREA9_IDS: [&str; 23] = [
    "accountTabs.inviteCount",
    "accountTabs.menuSignOutAndRemove",
    "composer.attachmentFallback",
    "composer.dropFiles",
    "composer.emojiClipped",
    "composer.emojiResize",
    "composer.emojiSizeSaveFailed",
    "composer.mentionLoading",
    "composer.mentionRoomNotification",
    "composer.mentionUsers",
    "diagnostics.saving",
    "imagePacks.errorPackAlreadyExists",
    "imagePacks.stateKeyLabel",
    "imagePacks.stateKeyPlaceholder",
    "navigation.opening",
    "settings.accountDeactivated",
    "settings.emailWhyShown",
    "settings.emailWhyShownDetail",
    "settings.signOutAndRemoveAction",
    "settings.signOutAndRemoveBody",
    "settings.signOutAndRemoveTitle",
    "settings.signOutOthersStay",
    "settings.signOutTarget",
];

struct LocaleGuard<'a>(std::sync::MutexGuard<'a, ()>);

impl LocaleGuard<'_> {
    fn lock() -> Self {
        let guard = LOCALE_LOCK
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let _ = i18n::set_locale(&LocaleSettings::default());
        Self(guard)
    }

    fn set(&self, tag: &str) {
        let _ = i18n::set_locale(&LocaleSettings {
            language_tag: Some(tag.into()),
            ..Default::default()
        });
        assert_eq!(i18n::language_tag(), tag);
    }
}

impl Drop for LocaleGuard<'_> {
    fn drop(&mut self) {
        let _ = i18n::set_locale(&LocaleSettings::default());
        let _ = &self.0;
    }
}

struct Blank;

impl Render for Blank {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div().w(px(900.)).h(px(760.))
    }
}

fn scratch_dir(tag: &str) -> PathBuf {
    let n = NEXT_CASE.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!(
        "koushi-gpui-area9-{tag}-{n}-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    dir
}

fn settle(cx: &mut VisualTestContext) {
    for _ in 0..4 {
        cx.run_until_parked();
        cx.update(|window, cx| {
            window.draw(cx).clear(cx);
        });
    }
}

fn painted(cx: &mut VisualTestContext) -> Vec<String> {
    cx.update(|window, _| {
        texts(window)
            .iter()
            .map(|line| line.text().to_string())
            .collect()
    })
}

fn contains_text(shown: &[String], expected: &str) -> bool {
    shown.iter().any(|line| line.contains(expected))
}

fn exists(cx: &mut VisualTestContext, id: impl Into<gpui_kit::ElementId>) -> bool {
    let id = id.into();
    cx.update(|window, _| window.try_find(id).is_some())
}

fn signed_in_state() -> AppState {
    let mut state = AppState::default();
    state.session = serde_json::from_value(serde_json::json!({
        "Ready": {
            "homeserver": "https://hs.example.invalid",
            "user_id": "@alice:example.invalid",
            "device_id": "DEVICE1",
        }
    }))
    .unwrap();
    state
}

fn sample_room(id: &str, name: &str) -> RoomSummary {
    serde_json::from_value(serde_json::json!({
        "room_id": id,
        "display_name": name,
        "display_label": name,
        "is_dm": false,
        "unread_count": 0,
        "notification_count": 0,
        "highlight_count": 0,
        "parent_space_ids": [],
    }))
    .unwrap()
}

fn sample_tab(
    id: &str,
    user: Option<&str>,
    homeserver: Option<&str>,
    status: AccountTabStatus,
    invite_count: u64,
    shows_counts: bool,
) -> AccountTabSummary {
    AccountTabSummary {
        id: id.into(),
        account_key: user.map(str::to_owned),
        homeserver: homeserver.map(str::to_owned),
        display_name: None,
        avatar_source_ref: None,
        avatar_mxc_uri: None,
        device_id: None,
        device_display_name: None,
        status,
        unread_count: 0,
        invite_count,
        shows_counts,
        hidden: false,
    }
}

#[test]
fn all_twenty_three_area9_ids_have_translations_in_all_five_languages() {
    let _guard = LocaleGuard::lock();
    for locale in LOCALES {
        for id in AREA9_IDS {
            let value = tf_in(locale, id, &[]);
            assert!(
                !value.is_empty() && value.as_ref() != id,
                "missing or raw catalogue entry for {id} in {locale}: {value}"
            );
        }
    }
}

#[gpui::test]
fn account_tab_invite_tooltip_and_sign_out_remove_menu_in_all_locales(cx: &mut TestAppContext) {
    let guard = LocaleGuard::lock();
    cx.update(|cx| {
        gpui_kit::init(cx);
        shortcuts::init(cx);
    });
    cx.executor().allow_parking();
    let dir = scratch_dir("shell-tabs");
    let (accounts, _) = Accounts::start(dir.join("accounts"), Credentials::Files).unwrap();
    let (accounts_tx, accounts_rx) = mpsc::unbounded();
    let tabs = cx.new(|cx| AccountTabs::new(accounts, accounts_rx, cx));
    let (bridge, _) = Bridge::start(dir.join("store")).unwrap();
    let (snapshots, rx) = mpsc::unbounded();
    let store = cx.new(|cx| Store::new(bridge, rx, cx));
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(Bounds::new(
            point(px(0.), px(0.)),
            size(px(1080.), px(720.)),
        ))),
        ..Default::default()
    };
    let window = cx.update(|cx| {
        let tabs = tabs.clone();
        let store = store.clone();
        cx.open_window(options, move |window, cx| {
            let view = cx.new(|cx| {
                let mut shell = Shell::new(tabs, None, window, cx);
                shell.mount_store(AccountTabId::from_string("tab-1".into()), store, window, cx);
                shell
            });
            cx.new(|cx| Root::new(view, window, cx))
        })
    });
    let window = cx.foreground_executor().block_test(window).unwrap();
    let mut vcx = VisualTestContext::from_window(window.into(), cx);
    snapshots
        .unbounded_send(BridgeMsg::State(Arc::new(signed_in_state())))
        .unwrap();

    for locale in LOCALES {
        guard.set(locale);
        // Zero invites: invite badge and its tooltip text are hidden.
        accounts_tx
            .unbounded_send(AccountsMsg::Tabs(AccountTabsSnapshot {
                selected_tab_id: "tab-1".into(),
                badge_count: 0,
                tabs: vec![
                    sample_tab(
                        "tab-1",
                        Some("@alice:example.invalid"),
                        Some("https://hs.example.invalid"),
                        AccountTabStatus::Ready,
                        0,
                        true,
                    ),
                    sample_tab(
                        "tab-2",
                        Some("@bob:example.invalid"),
                        Some("https://hs.example.invalid"),
                        AccountTabStatus::SignedOut,
                        4,
                        true,
                    ),
                ],
            }))
            .unwrap();
        settle(&mut vcx);
        assert!(
            !exists(&mut vcx, "account-tab-invite-tab-1"),
            "{locale}: invite badge should be hidden when invite_count == 0"
        );
        assert!(
            !exists(&mut vcx, "account-tab-invite-tab-2"),
            "{locale}: invite badge should be hidden on signed-out tab"
        );

        // Positive invite count on ready tab: badge and tooltip text appear.
        accounts_tx
            .unbounded_send(AccountsMsg::Tabs(AccountTabsSnapshot {
                selected_tab_id: "tab-1".into(),
                badge_count: 3,
                tabs: vec![
                    sample_tab(
                        "tab-1",
                        Some("@alice:example.invalid"),
                        Some("https://hs.example.invalid"),
                        AccountTabStatus::Ready,
                        3,
                        true,
                    ),
                    sample_tab(
                        "tab-2",
                        Some("@bob:example.invalid"),
                        Some("https://hs.example.invalid"),
                        AccountTabStatus::SignedOut,
                        0,
                        true,
                    ),
                ],
            }))
            .unwrap();
        settle(&mut vcx);
        let expected_invite = tf("accountTabs.inviteCount", &[("count", "3")]);
        assert!(
            exists(&mut vcx, "account-tab-invite-tab-1"),
            "{locale}: invite badge should render when invite_count > 0"
        );
        let shown = painted(&mut vcx);
        assert!(
            contains_text(&shown, expected_invite.as_ref()),
            "{locale}: expected invite tooltip text {expected_invite:?} in {shown:?}"
        );

        // Right-clicking the signed-in tab opens the menu with Sign out and remove tab.
        let tab1_center = vcx
            .update(|window, _| window.find("account-tab-tab-1").bounds())
            .center();
        vcx.simulate_mouse_down(tab1_center, MouseButton::Right, Modifiers::default());
        vcx.simulate_mouse_up(tab1_center, MouseButton::Right, Modifiers::default());
        settle(&mut vcx);
        let menu_remove = t("accountTabs.menuSignOutAndRemove");
        let menu_items: Vec<String> = vcx.update(|window, _| {
            window
                .elements()
                .into_iter()
                .filter_map(|el| el.label().map(str::to_owned))
                .collect()
        });
        let shown = painted(&mut vcx);
        assert!(
            contains_text(&shown, menu_remove.as_ref())
                || contains_text(&menu_items, menu_remove.as_ref()),
            "{locale}: expected {menu_remove:?} in context menu ({shown:?} / {menu_items:?})"
        );
        // Dismiss context menu.
        vcx.update(|window, cx| window.press("escape", cx));
        settle(&mut vcx);

        // Signed-out tab has no sign-out-and-remove menu.
        let tab2_center = vcx
            .update(|window, _| window.find("account-tab-tab-2").bounds())
            .center();
        vcx.simulate_mouse_down(tab2_center, MouseButton::Right, Modifiers::default());
        vcx.simulate_mouse_up(tab2_center, MouseButton::Right, Modifiers::default());
        settle(&mut vcx);
        let shown = painted(&mut vcx);
        assert!(
            !contains_text(&shown, menu_remove.as_ref()),
            "{locale}: signed-out tab must not offer {menu_remove:?}"
        );

        // NeedsVerification shows account settings + sign out + sign out and remove;
        // Error omits account settings but still shows sign out + sign out and remove.
        let menu_settings = t("accountTabs.menuAccountSettings");
        let menu_sign_out = t("accountTabs.menuSignOut");
        accounts_tx
            .unbounded_send(AccountsMsg::Tabs(AccountTabsSnapshot {
                selected_tab_id: "tab-1".into(),
                badge_count: 0,
                tabs: vec![
                    sample_tab(
                        "tab-1",
                        Some("@alice:example.invalid"),
                        Some("https://hs.example.invalid"),
                        AccountTabStatus::NeedsVerification,
                        0,
                        true,
                    ),
                    sample_tab(
                        "tab-2",
                        Some("@bob:example.invalid"),
                        Some("https://hs.example.invalid"),
                        AccountTabStatus::Error,
                        0,
                        true,
                    ),
                ],
            }))
            .unwrap();
        settle(&mut vcx);

        let tab1_center = vcx
            .update(|window, _| window.find("account-tab-tab-1").bounds())
            .center();
        vcx.simulate_mouse_down(tab1_center, MouseButton::Right, Modifiers::default());
        vcx.simulate_mouse_up(tab1_center, MouseButton::Right, Modifiers::default());
        settle(&mut vcx);
        let menu_items: Vec<String> = vcx.update(|window, _| {
            window
                .elements()
                .into_iter()
                .filter_map(|el| el.label().map(str::to_owned))
                .collect()
        });
        assert!(
            contains_text(&menu_items, menu_settings.as_ref())
                && contains_text(&menu_items, menu_sign_out.as_ref())
                && contains_text(&menu_items, menu_remove.as_ref()),
            "{locale}: NeedsVerification menu should offer settings, sign out, and sign out & remove ({menu_items:?})"
        );
        vcx.update(|window, cx| window.press("escape", cx));
        settle(&mut vcx);

        let tab2_center = vcx
            .update(|window, _| window.find("account-tab-tab-2").bounds())
            .center();
        vcx.simulate_mouse_down(tab2_center, MouseButton::Right, Modifiers::default());
        vcx.simulate_mouse_up(tab2_center, MouseButton::Right, Modifiers::default());
        settle(&mut vcx);
        let menu_items: Vec<String> = vcx.update(|window, _| {
            window
                .elements()
                .into_iter()
                .filter_map(|el| el.label().map(str::to_owned))
                .collect()
        });
        assert!(
            !contains_text(&menu_items, menu_settings.as_ref())
                && contains_text(&menu_items, menu_sign_out.as_ref())
                && contains_text(&menu_items, menu_remove.as_ref()),
            "{locale}: Error menu should omit account settings and keep sign out & remove ({menu_items:?})"
        );
        vcx.update(|window, cx| window.press("escape", cx));
        settle(&mut vcx);
    }
}

#[gpui::test]
fn sign_out_and_remove_lifecycle_and_failure_safety(cx: &mut TestAppContext) {
    let _guard = LocaleGuard::lock();
    cx.update(|cx| {
        gpui_kit::init(cx);
        shortcuts::init(cx);
    });
    cx.executor().allow_parking();
    let dir = scratch_dir("signout-remove-lifecycle");
    let (accounts, _) = Accounts::start(dir.join("accounts"), Credentials::Files).unwrap();
    let (accounts_tx, accounts_rx) = mpsc::unbounded();
    let tabs = cx.new(|cx| AccountTabs::new(accounts, accounts_rx, cx));
    let (bridge, _) = Bridge::start(dir.join("store")).unwrap();
    let (snapshots, rx) = mpsc::unbounded();
    let store = cx.new(|cx| Store::new(bridge, rx, cx));
    let recorded = Arc::new(Mutex::new(Vec::<TestTabAction>::new()));
    let shell_slot = std::rc::Rc::new(std::cell::RefCell::new(None));
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(Bounds::new(
            point(px(0.), px(0.)),
            size(px(1080.), px(720.)),
        ))),
        ..Default::default()
    };
    let window = cx.update(|cx| {
        let tabs = tabs.clone();
        let store = store.clone();
        let recorded = recorded.clone();
        let shell_slot = shell_slot.clone();
        cx.open_window(options, move |window, cx| {
            let view = cx.new(|cx| {
                let mut shell = Shell::new(tabs, None, window, cx);
                shell.set_tab_action_recorder(recorded);
                shell.mount_store(AccountTabId::from_string("tab-1".into()), store, window, cx);
                shell
            });
            *shell_slot.borrow_mut() = Some(view.clone());
            cx.new(|cx| Root::new(view, window, cx))
        })
    });
    let window = cx.foreground_executor().block_test(window).unwrap();
    let shell_entity = shell_slot.borrow().clone().unwrap();
    let mut vcx = VisualTestContext::from_window(window.into(), cx);
    snapshots
        .unbounded_send(BridgeMsg::State(Arc::new(signed_in_state())))
        .unwrap();

    let send_tabs = |tab1_status: AccountTabStatus, tab2_status: AccountTabStatus| {
        accounts_tx
            .unbounded_send(AccountsMsg::Tabs(AccountTabsSnapshot {
                selected_tab_id: "tab-1".into(),
                badge_count: 0,
                tabs: vec![
                    sample_tab(
                        "tab-1",
                        Some("@alice:example.invalid"),
                        Some("https://hs.example.invalid"),
                        tab1_status,
                        0,
                        true,
                    ),
                    sample_tab(
                        "tab-2",
                        Some("@bob:example.invalid"),
                        Some("https://hs.example.invalid"),
                        tab2_status,
                        0,
                        true,
                    ),
                ],
            }))
            .unwrap();
    };
    let closed_tabs = |recorded: &Arc<Mutex<Vec<TestTabAction>>>| -> Vec<String> {
        recorded
            .lock()
            .unwrap()
            .iter()
            .filter_map(|action| match action {
                TestTabAction::Close(id) => Some(id.as_str().to_owned()),
                _ => None,
            })
            .collect()
    };
    let open_remove_dialog = |vcx: &mut VisualTestContext| {
        let tab1_center = vcx
            .update(|window, _| window.find("account-tab-tab-1").bounds())
            .center();
        vcx.simulate_mouse_down(tab1_center, MouseButton::Right, Modifiers::default());
        vcx.simulate_mouse_up(tab1_center, MouseButton::Right, Modifiers::default());
        settle(vcx);
        let menu_remove = t("accountTabs.menuSignOutAndRemove");
        let item_bounds = vcx
            .update(|window, _| {
                window
                    .elements()
                    .into_iter()
                    .find(|el| el.label() == Some(menu_remove.as_ref()))
                    .map(|el| el.bounds())
            })
            .expect("sign out and remove menu item");
        vcx.simulate_mouse_down(
            item_bounds.center(),
            MouseButton::Left,
            Modifiers::default(),
        );
        vcx.simulate_mouse_up(
            item_bounds.center(),
            MouseButton::Left,
            Modifiers::default(),
        );
        settle(vcx);
    };
    let click_button_with_label = |vcx: &mut VisualTestContext, label: &str| {
        let bounds = vcx
            .update(|window, _| {
                window
                    .elements()
                    .into_iter()
                    .find(|el| el.role() == Some(Role::Button) && el.label() == Some(label))
                    .map(|el| el.bounds())
            })
            .unwrap_or_else(|| panic!("expected button with label {label:?}"));
        vcx.simulate_mouse_down(bounds.center(), MouseButton::Left, Modifiers::default());
        vcx.simulate_mouse_up(bounds.center(), MouseButton::Left, Modifiers::default());
        settle(vcx);
    };

    send_tabs(AccountTabStatus::Ready, AccountTabStatus::Ready);
    settle(&mut vcx);

    // 1. Cancelling "Sign out and remove" marks nothing and leaves tab-1 intact.
    open_remove_dialog(&mut vcx);
    let cancel_label = t("action.cancel");
    click_button_with_label(&mut vcx, cancel_label.as_ref());
    send_tabs(AccountTabStatus::SignedOut, AccountTabStatus::Ready);
    settle(&mut vcx);
    assert!(
        closed_tabs(&recorded).is_empty(),
        "cancelling sign-out-and-remove must not close any tab"
    );

    // Re-mount tab-1 with our controlled store for the next case.
    send_tabs(AccountTabStatus::Ready, AccountTabStatus::Ready);
    settle(&mut vcx);
    vcx.update(|window, cx| {
        shell_entity.update(cx, |shell, cx| {
            shell.mount_store(
                AccountTabId::from_string("tab-1".into()),
                store.clone(),
                window,
                cx,
            );
        });
    });
    settle(&mut vcx);

    // 2. Failed "Sign out and remove" followed by plain confirm_sign_out (rail / app / sessions)
    //    must NOT remove tab-1 once it signs out.
    open_remove_dialog(&mut vcx);
    let prev = vcx.update(|_, cx| {
        store
            .read(cx)
            .bridge()
            .send(|request_id| CoreCommand::App(AppCommand::CloseFocusedContext { request_id }))
    });
    let remove_action = t("settings.signOutAndRemoveAction");
    click_button_with_label(&mut vcx, remove_action.as_ref());
    let failed_logout_req = RequestId {
        connection_id: prev.connection_id,
        sequence: prev.sequence + 1,
    };
    snapshots
        .unbounded_send(BridgeMsg::Failed {
            request_id: failed_logout_req,
            failure: CoreFailure::SessionRequired,
        })
        .unwrap();
    settle(&mut vcx);
    assert!(
        closed_tabs(&recorded).is_empty(),
        "failed sign-out-and-remove must not close tab"
    );

    // Now confirm a plain sign-out via confirm_sign_out (as rail/app/sessions do).
    let shared = store.clone();
    vcx.update(|window, cx| settings::confirm_sign_out(shared, window, cx));
    settle(&mut vcx);
    let prev_plain = vcx.update(|_, cx| {
        store
            .read(cx)
            .bridge()
            .send(|request_id| CoreCommand::App(AppCommand::CloseFocusedContext { request_id }))
    });
    let plain_action = t("settings.signOutConfirmAction");
    click_button_with_label(&mut vcx, plain_action.as_ref());
    let plain_logout_req = RequestId {
        connection_id: prev_plain.connection_id,
        sequence: prev_plain.sequence + 1,
    };
    snapshots
        .unbounded_send(BridgeMsg::Event(CoreEvent::Account(
            AccountEvent::LoggedOut {
                request_id: plain_logout_req,
                account_key: AccountKey("@alice:example.invalid".into()),
            },
        )))
        .unwrap();
    send_tabs(AccountTabStatus::SignedOut, AccountTabStatus::Ready);
    settle(&mut vcx);
    assert!(
        closed_tabs(&recorded).is_empty(),
        "plain sign-out after a failed sign-out-and-remove must leave tab-1 in the strip"
    );

    // 3. An unrelated LoggedOut (e.g. account deactivation / change homeserver) while
    //    a sign-out-and-remove is in flight must also clear the mark without closing tab-1.
    send_tabs(AccountTabStatus::Ready, AccountTabStatus::Ready);
    settle(&mut vcx);
    vcx.update(|window, cx| {
        shell_entity.update(cx, |shell, cx| {
            shell.mount_store(
                AccountTabId::from_string("tab-1".into()),
                store.clone(),
                window,
                cx,
            );
        });
    });
    settle(&mut vcx);
    open_remove_dialog(&mut vcx);
    let prev_unrel = vcx.update(|_, cx| {
        store
            .read(cx)
            .bridge()
            .send(|request_id| CoreCommand::App(AppCommand::CloseFocusedContext { request_id }))
    });
    click_button_with_label(&mut vcx, remove_action.as_ref());
    let other_req = RequestId {
        connection_id: prev_unrel.connection_id,
        sequence: prev_unrel.sequence + 99,
    };
    snapshots
        .unbounded_send(BridgeMsg::Event(CoreEvent::Account(
            AccountEvent::LoggedOut {
                request_id: other_req,
                account_key: AccountKey("@alice:example.invalid".into()),
            },
        )))
        .unwrap();
    send_tabs(AccountTabStatus::SignedOut, AccountTabStatus::Ready);
    settle(&mut vcx);
    assert!(
        closed_tabs(&recorded).is_empty(),
        "unrelated LoggedOut must not trigger tab removal"
    );

    // 4. Confirming "Sign out and remove" -> matching LoggedOut + SignedOut removes ONLY tab-1
    //    and leaves tab-2 untouched (tested with LoggedOut before SignedOut).
    send_tabs(AccountTabStatus::Ready, AccountTabStatus::Ready);
    settle(&mut vcx);
    vcx.update(|window, cx| {
        shell_entity.update(cx, |shell, cx| {
            shell.mount_store(
                AccountTabId::from_string("tab-1".into()),
                store.clone(),
                window,
                cx,
            );
        });
    });
    settle(&mut vcx);
    open_remove_dialog(&mut vcx);
    let prev_ok = vcx.update(|_, cx| {
        store
            .read(cx)
            .bridge()
            .send(|request_id| CoreCommand::App(AppCommand::CloseFocusedContext { request_id }))
    });
    click_button_with_label(&mut vcx, remove_action.as_ref());
    let ok_req = RequestId {
        connection_id: prev_ok.connection_id,
        sequence: prev_ok.sequence + 1,
    };
    snapshots
        .unbounded_send(BridgeMsg::Event(CoreEvent::Account(
            AccountEvent::LoggedOut {
                request_id: ok_req,
                account_key: AccountKey("@alice:example.invalid".into()),
            },
        )))
        .unwrap();
    settle(&mut vcx);
    assert!(
        closed_tabs(&recorded).is_empty(),
        "tab must wait for SignedOut tab status before closing"
    );
    send_tabs(AccountTabStatus::SignedOut, AccountTabStatus::Ready);
    settle(&mut vcx);
    assert_eq!(
        closed_tabs(&recorded),
        vec!["tab-1".to_owned()],
        "confirmed sign-out-and-remove must close only tab-1 and leave tab-2 untouched"
    );

    // 5. Same when SignedOut arrives before LoggedOut (and even if tab-2 is also SignedOut).
    recorded.lock().unwrap().clear();
    send_tabs(AccountTabStatus::Ready, AccountTabStatus::Ready);
    settle(&mut vcx);
    vcx.update(|window, cx| {
        shell_entity.update(cx, |shell, cx| {
            shell.mount_store(
                AccountTabId::from_string("tab-1".into()),
                store.clone(),
                window,
                cx,
            );
        });
    });
    settle(&mut vcx);
    open_remove_dialog(&mut vcx);
    let prev_rev = vcx.update(|_, cx| {
        store
            .read(cx)
            .bridge()
            .send(|request_id| CoreCommand::App(AppCommand::CloseFocusedContext { request_id }))
    });
    click_button_with_label(&mut vcx, remove_action.as_ref());
    let rev_req = RequestId {
        connection_id: prev_rev.connection_id,
        sequence: prev_rev.sequence + 1,
    };
    send_tabs(AccountTabStatus::SignedOut, AccountTabStatus::SignedOut);
    settle(&mut vcx);
    assert!(
        closed_tabs(&recorded).is_empty(),
        "SignedOut alone must wait for matching LoggedOut before closing"
    );
    snapshots
        .unbounded_send(BridgeMsg::Event(CoreEvent::Account(
            AccountEvent::LoggedOut {
                request_id: rev_req,
                account_key: AccountKey("@alice:example.invalid".into()),
            },
        )))
        .unwrap();
    settle(&mut vcx);
    assert_eq!(
        closed_tabs(&recorded),
        vec!["tab-1".to_owned()],
        "matching LoggedOut after SignedOut must close only tab-1 and leave tab-2 untouched"
    );

    // 6. A failed Accounts::close leaves the tab in place: it leaves Closing
    //    and reopens the prefilled sign-in form.
    recorded.lock().unwrap().clear();
    send_tabs(AccountTabStatus::Ready, AccountTabStatus::Ready);
    settle(&mut vcx);
    vcx.update(|window, cx| {
        shell_entity.update(cx, |shell, cx| {
            shell.mount_store(
                AccountTabId::from_string("tab-1".into()),
                store.clone(),
                window,
                cx,
            );
        });
    });
    settle(&mut vcx);
    open_remove_dialog(&mut vcx);
    let prev_fail = vcx.update(|_, cx| {
        store
            .read(cx)
            .bridge()
            .send(|request_id| CoreCommand::App(AppCommand::CloseFocusedContext { request_id }))
    });
    click_button_with_label(&mut vcx, remove_action.as_ref());
    let fail_req = RequestId {
        connection_id: prev_fail.connection_id,
        sequence: prev_fail.sequence + 1,
    };
    snapshots
        .unbounded_send(BridgeMsg::Event(CoreEvent::Account(
            AccountEvent::LoggedOut {
                request_id: fail_req,
                account_key: AccountKey("@alice:example.invalid".into()),
            },
        )))
        .unwrap();
    settle(&mut vcx);
    send_tabs(AccountTabStatus::SignedOut, AccountTabStatus::Ready);
    settle(&mut vcx);
    assert_eq!(
        closed_tabs(&recorded),
        vec!["tab-1".to_owned()],
        "confirmed sign-out-and-remove must request closing tab-1"
    );
    accounts_tx
        .unbounded_send(AccountsMsg::CloseResult {
            tab: AccountTabId::from_string("tab-1".into()),
            closed: false,
        })
        .unwrap();
    settle(&mut vcx);
    assert!(
        exists(&mut vcx, "sign-in"),
        "a failed close must reopen the sign-in form"
    );
    let prefilled: Vec<String> = vcx.update(|window, _| {
        window
            .elements()
            .into_iter()
            .filter_map(|element| element.value().map(str::to_owned))
            .collect()
    });
    assert!(
        prefilled
            .iter()
            .any(|value| value.contains("@alice:example.invalid")),
        "the reopened sign-in form must be prefilled: {prefilled:?}"
    );

    // A later sign-in and sign-out in the same view opens the form again.
    send_tabs(AccountTabStatus::Ready, AccountTabStatus::Ready);
    settle(&mut vcx);
    send_tabs(AccountTabStatus::SignedOut, AccountTabStatus::Ready);
    settle(&mut vcx);
    assert!(
        exists(&mut vcx, "sign-in"),
        "a later sign-out after a failed close must reopen the sign-in form"
    );
}

#[gpui::test]
fn reset_identity_confirmation_shows_sign_out_target_in_all_locales(cx: &mut TestAppContext) {
    let guard = LocaleGuard::lock();
    cx.update(gpui_kit::init);
    cx.executor().allow_parking();
    let dir = scratch_dir("reset-identity-target");
    let (bridge, _) = Bridge::start(dir).unwrap();
    let (tx, rx) = mpsc::unbounded();
    let store = cx.new(|cx| Store::new(bridge, rx, cx));
    let (_root, vcx) = cx.add_window_view(|window, cx| {
        let view = cx.new(|_| Blank);
        Root::new(view, window, cx)
    });

    for locale in LOCALES {
        guard.set(locale);
        tx.unbounded_send(BridgeMsg::State(Arc::new(signed_in_state())))
            .unwrap();
        let shared = store.clone();
        vcx.update(|window, cx| {
            SettingsDialog::open_page(shared, Page::Encryption, window, cx);
        });
        settle(vcx);
        vcx.update(|window, cx| window.click("reset-identity", cx));
        settle(vcx);

        let expected_target = tf(
            "settings.signOutTarget",
            &[
                ("userId", "@alice:example.invalid"),
                ("homeserver", "https://hs.example.invalid"),
            ],
        );
        let expected_body = t("trust.resetIdentityConfirmBody");
        let alerts: Vec<_> = vcx.update(|window, _| {
            window
                .elements()
                .into_iter()
                .filter(|node| node.role() == Some(Role::AlertDialog))
                .collect()
        });
        assert_eq!(alerts.len(), 1, "{locale}: expected reset-identity alert");
        let desc = alerts[0].description().unwrap_or_default();
        assert!(
            desc.contains(expected_target.as_ref()),
            "{locale}: missing signOutTarget in Reset Identity dialog {desc:?}"
        );
        assert!(
            desc.contains(expected_body.as_ref()),
            "{locale}: missing resetIdentityConfirmBody in {desc:?}"
        );

        vcx.update(|window, cx| window.press("escape", cx));
        settle(vcx);
        vcx.update(|window, cx| window.press("escape", cx));
        settle(vcx);
    }
}

#[gpui::test]
fn sign_out_confirmation_dialogs_in_all_locales(cx: &mut TestAppContext) {
    let guard = LocaleGuard::lock();
    cx.update(gpui_kit::init);
    cx.executor().allow_parking();
    let dir = scratch_dir("signout-dialog");
    let (accounts, _) = Accounts::start(dir.join("accounts"), Credentials::Files).unwrap();
    let (accounts_tx, accounts_rx) = mpsc::unbounded();
    let _tabs = cx.new(|cx| AccountTabs::new(accounts, accounts_rx, cx));
    let (bridge, _) = Bridge::start(dir.join("store")).unwrap();
    let (snapshots, rx) = mpsc::unbounded();
    let store = cx.new(|cx| Store::new(bridge, rx, cx));
    snapshots
        .unbounded_send(BridgeMsg::State(Arc::new(signed_in_state())))
        .unwrap();
    let (_root, vcx) = cx.add_window_view(|window, cx| {
        let view = cx.new(|_| Blank);
        Root::new(view, window, cx)
    });
    settle(vcx);

    for locale in LOCALES {
        guard.set(locale);
        let expected_target = tf(
            "settings.signOutTarget",
            &[
                ("userId", "@alice:example.invalid"),
                ("homeserver", "https://hs.example.invalid"),
            ],
        );
        let expected_others = t("settings.signOutOthersStay");
        let expected_remove_title = tf(
            "settings.signOutAndRemoveTitle",
            &[("account", "@alice:example.invalid")],
        );
        let expected_remove_body = t("settings.signOutAndRemoveBody");
        let expected_remove_action = t("settings.signOutAndRemoveAction");
        let expected_keep_title = tf(
            "settings.signOutAccountTitle",
            &[("account", "@alice:example.invalid")],
        );
        let expected_keep_body = t("settings.signOutBody");

        // Single signed-in account (other tab is SignedOut): no signOutOthersStay.
        accounts_tx
            .unbounded_send(AccountsMsg::Tabs(AccountTabsSnapshot {
                selected_tab_id: "tab-1".into(),
                badge_count: 0,
                tabs: vec![
                    sample_tab(
                        "tab-1",
                        Some("@alice:example.invalid"),
                        Some("https://hs.example.invalid"),
                        AccountTabStatus::Ready,
                        0,
                        true,
                    ),
                    sample_tab(
                        "tab-2",
                        Some("@bob:example.invalid"),
                        Some("https://hs.example.invalid"),
                        AccountTabStatus::SignedOut,
                        0,
                        true,
                    ),
                ],
            }))
            .unwrap();
        settle(vcx);

        let shared = store.clone();
        vcx.update(|window, cx| {
            settings::confirm_sign_out_with_options(
                shared,
                Some("tab-1".into()),
                false,
                None,
                window,
                cx,
            );
        });
        settle(vcx);
        let alerts: Vec<_> = vcx.update(|window, _| {
            window
                .elements()
                .into_iter()
                .filter(|node| node.role() == Some(Role::AlertDialog))
                .collect()
        });
        assert_eq!(alerts.len(), 1, "{locale}: expected sign-out alert");
        assert_eq!(alerts[0].label(), Some(expected_keep_title.as_ref()));
        let desc = alerts[0].description().unwrap_or_default();
        assert!(
            desc.contains(expected_target.as_ref()),
            "{locale}: missing signOutTarget in {desc:?}"
        );
        assert!(
            desc.contains(expected_keep_body.as_ref()),
            "{locale}: missing signOutBody in {desc:?}"
        );
        assert!(
            !desc.contains(expected_others.as_ref()),
            "{locale}: signOutOthersStay must be hidden when no other account is signed in"
        );
        assert!(
            !desc.contains(expected_remove_body.as_ref()),
            "{locale}: signOutAndRemoveBody must be hidden for regular sign-out"
        );
        vcx.update(|window, cx| window.press("escape", cx));
        settle(vcx);

        // Two signed-in accounts + remove_tab = true: shows target, remove copy, action, and othersStay.
        accounts_tx
            .unbounded_send(AccountsMsg::Tabs(AccountTabsSnapshot {
                selected_tab_id: "tab-1".into(),
                badge_count: 0,
                tabs: vec![
                    sample_tab(
                        "tab-1",
                        Some("@alice:example.invalid"),
                        Some("https://hs.example.invalid"),
                        AccountTabStatus::Ready,
                        0,
                        true,
                    ),
                    sample_tab(
                        "tab-2",
                        Some("@bob:example.invalid"),
                        Some("https://hs.example.invalid"),
                        AccountTabStatus::Ready,
                        0,
                        true,
                    ),
                ],
            }))
            .unwrap();
        settle(vcx);

        let shared = store.clone();
        vcx.update(|window, cx| {
            settings::confirm_sign_out_with_options(
                shared,
                Some("tab-1".into()),
                true,
                None,
                window,
                cx,
            );
        });
        settle(vcx);
        let alerts: Vec<_> = vcx.update(|window, _| {
            window
                .elements()
                .into_iter()
                .filter(|node| node.role() == Some(Role::AlertDialog))
                .collect()
        });
        assert_eq!(
            alerts.len(),
            1,
            "{locale}: expected sign-out-and-remove alert"
        );
        assert_eq!(alerts[0].label(), Some(expected_remove_title.as_ref()));
        let desc = alerts[0].description().unwrap_or_default();
        assert!(
            desc.contains(expected_target.as_ref()),
            "{locale}: missing signOutTarget in {desc:?}"
        );
        assert!(
            desc.contains(expected_remove_body.as_ref()),
            "{locale}: missing signOutAndRemoveBody in {desc:?}"
        );
        assert!(
            desc.contains(expected_others.as_ref()),
            "{locale}: missing signOutOthersStay in {desc:?}"
        );
        let button_labels: Vec<String> = vcx.update(|window, _| {
            window
                .elements()
                .into_iter()
                .filter(|el| el.role() == Some(Role::Button))
                .filter_map(|el| el.label().map(str::to_owned))
                .collect()
        });
        assert!(
            contains_text(&button_labels, expected_remove_action.as_ref()),
            "{locale}: missing {expected_remove_action:?} in dialog buttons {button_labels:?}"
        );
        vcx.update(|window, cx| window.press("escape", cx));
        settle(vcx);
    }
}

#[gpui::test]
fn account_deactivated_and_image_packs_texts_in_all_locales(cx: &mut TestAppContext) {
    let guard = LocaleGuard::lock();
    cx.update(gpui_kit::init);
    cx.executor().allow_parking();
    let dir = scratch_dir("settings-account");
    let (bridge, _) = Bridge::start(dir).unwrap();
    let (tx, rx) = mpsc::unbounded();
    let store = cx.new(|cx| Store::new(bridge, rx, cx));
    let (_root, vcx) = cx.add_window_view(|window, cx| {
        let view = cx.new(|_| Blank);
        Root::new(view, window, cx)
    });

    for locale in LOCALES {
        guard.set(locale);
        let mut state = signed_in_state();
        state.rooms = vec![sample_room("!room:example.invalid", "Lab")].into();
        state.image_packs.load = ImagePacksLoadState::Loaded;
        tx.unbounded_send(BridgeMsg::State(Arc::new(state.clone())))
            .unwrap();
        let shared = store.clone();
        vcx.update(|window, cx| {
            SettingsDialog::open_page(shared, Page::Account, window, cx);
        });
        settle(vcx);

        // Idle: accountDeactivated, errorPackAlreadyExists, and stateKeyLabel are all hidden.
        let shown = painted(vcx);
        assert!(
            !exists(vcx, "deactivate-success"),
            "{locale}: idle deactivate"
        );
        assert!(
            !contains_text(&shown, t("settings.accountDeactivated").as_ref()),
            "{locale}: accountDeactivated should be hidden when idle"
        );
        assert!(
            !contains_text(&shown, t("imagePacks.errorPackAlreadyExists").as_ref()),
            "{locale}: errorPackAlreadyExists should be hidden when idle"
        );
        assert!(
            !exists(vcx, "image-pack-state-key"),
            "{locale}: stateKeyLabel should be hidden in account scope"
        );

        // DeactivateAccount succeeded + PackAlreadyExists failure: both texts appear.
        state.account_management = AccountManagementState::Succeeded {
            request_id: 1,
            operation: AccountManagementOperation::DeactivateAccount,
        };
        state.image_packs.operation = ImagePacksOperationState::Failed {
            request_id: 2,
            operation: ImagePacksOperation::CreatePack,
            failure_kind: ImagePacksFailureKind::PackAlreadyExists,
        };
        tx.unbounded_send(BridgeMsg::State(Arc::new(state.clone())))
            .unwrap();
        settle(vcx);
        let shown = painted(vcx);
        assert!(
            exists(vcx, "deactivate-success")
                && contains_text(&shown, t("settings.accountDeactivated").as_ref()),
            "{locale}: expected accountDeactivated in {shown:?}"
        );
        assert!(
            exists(vcx, "image-packs-status")
                && contains_text(&shown, t("imagePacks.errorPackAlreadyExists").as_ref()),
            "{locale}: expected errorPackAlreadyExists in {shown:?}"
        );
        assert!(
            !contains_text(&shown, t("imagePacks.errorDuplicateShortcode").as_ref()),
            "{locale}: PackAlreadyExists must not map to errorDuplicateShortcode"
        );

        // Scroll down to ImagePacksSection, switch scope to Room -> stateKeyLabel & placeholder appear.
        vcx.update(|window, cx| {
            window.scroll(
                "avatar-upload",
                gpui_kit::ScrollDelta::Pixels(point(px(0.), px(-1500.))),
                cx,
            );
        });
        settle(vcx);
        vcx.update(|window, cx| window.click("image-pack-scope", cx));
        settle(vcx);
        // Select the second option ("Room" scope).
        vcx.update(|window, cx| {
            window.press("down", cx);
            window.press("enter", cx);
        });
        settle(vcx);
        let shown = painted(vcx);
        assert!(
            exists(vcx, "image-pack-state-key")
                && contains_text(&shown, t("imagePacks.stateKeyLabel").as_ref()),
            "{locale}: expected stateKeyLabel in room scope ({shown:?})"
        );
        let placeholders: Vec<String> = vcx.update(|window, _| {
            window
                .elements()
                .into_iter()
                .filter_map(|el| el.placeholder().map(str::to_owned))
                .collect()
        });
        let expected_placeholder = t("imagePacks.stateKeyPlaceholder");
        assert!(
            contains_text(&placeholders, expected_placeholder.as_ref())
                || contains_text(&shown, expected_placeholder.as_ref()),
            "{locale}: expected stateKeyPlaceholder {expected_placeholder:?} in {placeholders:?}"
        );

        // Empty rooms list hides state key field even in room scope.
        let mut no_rooms = state.clone();
        no_rooms.rooms = Vec::new().into();
        tx.unbounded_send(BridgeMsg::State(Arc::new(no_rooms)))
            .unwrap();
        settle(vcx);
        assert!(
            !exists(vcx, "image-pack-state-key"),
            "{locale}: stateKeyLabel should be hidden when there are no rooms"
        );

        vcx.update(|window, cx| window.press("escape", cx));
        settle(vcx);
    }
}

#[gpui::test]
fn email_why_shown_disclosure_in_all_locales(cx: &mut TestAppContext) {
    let guard = LocaleGuard::lock();
    cx.update(gpui_kit::init);
    cx.executor().allow_parking();
    let dir = scratch_dir("email-why-shown");
    let (bridge, _) = Bridge::start(dir).unwrap();
    let (tx, rx) = mpsc::unbounded();
    let store = cx.new(|cx| Store::new(bridge, rx, cx));
    let (_root, vcx) = cx.add_window_view(|window, cx| {
        let view = cx.new(|_| Blank);
        Root::new(view, window, cx)
    });

    for locale in LOCALES {
        guard.set(locale);
        let mut state = signed_in_state();
        state.account_notifications.snapshot = Some(AccountNotificationsSnapshot {
            account_push_enabled: true,
            categories: NotificationCategoryStates {
                direct_messages: NotificationCategoryState::On,
                group_messages: NotificationCategoryState::On,
                mentions_and_replies: NotificationCategoryState::On,
                invites: NotificationCategoryState::On,
            },
            encrypted_event_push: false,
            keywords: Vec::new(),
            emails: Vec::new(),
            email_management: NotificationEmailManagement::Available,
            server_email_delivery: ServerEmailDelivery::Unknown,
            unverified_email_pusher_count: 0,
        });
        tx.unbounded_send(BridgeMsg::State(Arc::new(state.clone())))
            .unwrap();
        let shared = store.clone();
        vcx.update(|window, cx| {
            SettingsDialog::open_page(shared, Page::Notifications, window, cx);
        });
        settle(vcx);
        vcx.update(|window, cx| window.click("notifications-tab-2", cx));
        settle(vcx);

        // No verified emails: disclosure summary and detail are hidden.
        let shown = painted(vcx);
        assert!(!exists(vcx, "email-why-shown"), "{locale}: empty emails");
        assert!(
            !contains_text(&shown, t("settings.emailWhyShown").as_ref()),
            "{locale}: emailWhyShown must be hidden without verified emails"
        );
        assert!(
            !contains_text(&shown, t("settings.emailWhyShownDetail").as_ref()),
            "{locale}: emailWhyShownDetail must be hidden without verified emails"
        );

        // Verified email present, disclosure collapsed: summary visible, detail hidden.
        state
            .account_notifications
            .snapshot
            .as_mut()
            .unwrap()
            .emails = vec![NotificationEmailAddress {
            address: "alice@example.invalid".into(),
            notifications_active: true,
        }];
        tx.unbounded_send(BridgeMsg::State(Arc::new(state)))
            .unwrap();
        settle(vcx);
        let shown = painted(vcx);
        assert!(
            exists(vcx, "email-why-shown")
                && contains_text(&shown, t("settings.emailWhyShown").as_ref()),
            "{locale}: expected emailWhyShown in {shown:?}"
        );
        assert!(
            !exists(vcx, "email-why-shown-detail")
                && !contains_text(&shown, t("settings.emailWhyShownDetail").as_ref()),
            "{locale}: emailWhyShownDetail must be hidden until expanded"
        );

        // Click summary -> detail appears.
        vcx.update(|window, cx| window.click("email-why-shown", cx));
        settle(vcx);
        let shown = painted(vcx);
        assert!(
            exists(vcx, "email-why-shown-detail")
                && contains_text(&shown, t("settings.emailWhyShownDetail").as_ref()),
            "{locale}: expected emailWhyShownDetail after toggle in {shown:?}"
        );

        vcx.update(|window, cx| window.press("escape", cx));
        settle(vcx);
    }
}

#[gpui::test]
fn composer_drop_overlay_attachment_fallback_and_mentions_in_all_locales(cx: &mut TestAppContext) {
    let guard = LocaleGuard::lock();
    cx.update(gpui_kit::init);
    cx.executor().allow_parking();
    let dir = scratch_dir("composer-area9");
    let (bridge, _) = Bridge::start(dir).unwrap();
    let (tx, rx) = mpsc::unbounded();
    let store = cx.new(|cx| Store::new(bridge, rx, cx));
    let key = TimelineKey::room(
        AccountKey("@alice:example.invalid".into()),
        "!room:example.invalid",
    );
    let mut composer = None;
    let (_root, vcx) = cx.add_window_view(|window, cx| {
        let view =
            cx.new(|cx| Composer::new(store.clone(), key.clone(), "Message".into(), window, cx));
        view.update(cx, |c, cx| c.focus(window, cx));
        composer = Some(view.clone());
        Root::new(view, window, cx)
    });
    let composer = composer.unwrap();
    settle(vcx);

    for locale in LOCALES {
        guard.set(locale);
        let mut base = signed_in_state();
        base.timeline.room_id = Some("!room:example.invalid".into());
        tx.unbounded_send(BridgeMsg::State(Arc::new(base.clone())))
            .unwrap();
        settle(vcx);

        // 1. Drop overlay: hidden before drag, shown while dragging over composer, hidden on exit.
        let drop_text = t("composer.dropFiles");
        assert!(!exists(vcx, "composer-drop-overlay"));
        assert!(!contains_text(&painted(vcx), drop_text.as_ref()));

        let at = vcx.update(|window, _| point(window.viewport_size().width / 2., px(40.)));
        vcx.update(|window, cx| {
            let paths = ExternalPaths(vec![PathBuf::from("/tmp/example.txt")].into());
            for event in [
                FileDropEvent::Entered {
                    position: at,
                    paths,
                },
                FileDropEvent::Pending { position: at },
            ] {
                window.dispatch_event(event.to_platform_input(), cx);
            }
        });
        settle(vcx);
        assert!(
            exists(vcx, "composer-drop-overlay")
                && contains_text(&painted(vcx), drop_text.as_ref()),
            "{locale}: expected drop overlay {drop_text:?}"
        );

        vcx.update(|window, cx| {
            window.dispatch_event(FileDropEvent::Exited.to_platform_input(), cx);
        });
        settle(vcx);
        assert!(
            !exists(vcx, "composer-drop-overlay"),
            "{locale}: drop overlay should disappear on exit"
        );

        // 2. Attachment fallback: shown when filename is empty, hidden when filename is present.
        let staged_file = |id: &str, name: &str, mime: &str| -> StagedUploadItem {
            serde_json::from_value(serde_json::json!({
                "staged_id": id,
                "room_id": "!room:example.invalid",
                "position": 0,
                "filename": name,
                "mime_type": mime,
                "byte_count": 128,
                "kind": {"kind": "file"},
                "caption": null,
                "compression_choice": {"kind": "notApplicable"},
                "preparation": {"kind": "preparing"},
            }))
            .unwrap()
        };
        let mut unnamed = base.clone();
        unnamed.timeline.staged_uploads = vec![staged_file("s1", "", "application/octet-stream")];
        tx.unbounded_send(BridgeMsg::State(Arc::new(unnamed)))
            .unwrap();
        settle(vcx);
        let fallback = t("composer.attachmentFallback");
        let shown = painted(vcx);
        assert!(
            contains_text(&shown, fallback.as_ref()),
            "{locale}: expected attachmentFallback {fallback:?} in {shown:?}"
        );

        let mut named = base.clone();
        named.timeline.staged_uploads = vec![staged_file("s2", "notes.pdf", "application/pdf")];
        tx.unbounded_send(BridgeMsg::State(Arc::new(named)))
            .unwrap();
        settle(vcx);
        let shown = painted(vcx);
        assert!(
            contains_text(&shown, "notes.pdf") && !contains_text(&shown, fallback.as_ref()),
            "{locale}: named attachment must not show fallback {fallback:?} ({shown:?})"
        );

        // Clear staged uploads so upload dialog closes.
        tx.unbounded_send(BridgeMsg::State(Arc::new(base.clone())))
            .unwrap();
        settle(vcx);

        // 3. Mention sections & loading:
        let users_heading = t("composer.mentionUsers");
        let room_heading = t("composer.mentionRoomNotification");
        let loading_text = t("composer.mentionLoading");

        let mut loading_only = base.clone();
        loading_only.mention_candidates.targets = vec![MentionCandidatesTarget {
            room_id: "!room:example.invalid".into(),
            generation: 1,
            request_id: 1,
            query: String::new(),
            surface: MentionSurface::Main,
            completeness: MentionCandidatesCompleteness::Loading,
            candidates: Vec::new(),
            room_mention_allowed: RoomMentionPermission::Denied,
            failure_kind: None,
        }];
        tx.unbounded_send(BridgeMsg::State(Arc::new(loading_only)))
            .unwrap();
        vcx.update(|window, cx| {
            composer.update(cx, |c, cx| {
                c.focus(window, cx);
                c.type_text("@", window, cx);
            });
        });
        settle(vcx);
        let shown = painted(vcx);
        assert!(
            exists(vcx, "mention-loading") && contains_text(&shown, loading_text.as_ref()),
            "{locale}: expected mentionLoading {loading_text:?} in {shown:?}"
        );
        assert!(!exists(vcx, "mention-section-users"));
        assert!(!exists(vcx, "mention-section-room"));

        // Partial with both users and @room allowed: all three appear.
        let mut partial_both = base.clone();
        partial_both.mention_candidates.targets = vec![MentionCandidatesTarget {
            room_id: "!room:example.invalid".into(),
            generation: 2,
            request_id: 2,
            query: String::new(),
            surface: MentionSurface::Main,
            completeness: MentionCandidatesCompleteness::Partial,
            candidates: vec![MentionCandidate {
                user_id: "@bob:example.invalid".into(),
                display_label: Some("Bob".into()),
                original_display_label: Some("Bob".into()),
                avatar: None,
                membership: MentionCandidateMembership::Joined,
            }],
            room_mention_allowed: RoomMentionPermission::Allowed,
            failure_kind: None,
        }];
        tx.unbounded_send(BridgeMsg::State(Arc::new(partial_both)))
            .unwrap();
        settle(vcx);
        let shown = painted(vcx);
        assert!(
            exists(vcx, "mention-section-users") && contains_text(&shown, users_heading.as_ref()),
            "{locale}: expected mentionUsers {users_heading:?} in {shown:?}"
        );
        assert!(
            exists(vcx, "mention-section-room") && contains_text(&shown, room_heading.as_ref()),
            "{locale}: expected mentionRoomNotification {room_heading:?} in {shown:?}"
        );
        assert!(
            exists(vcx, "mention-loading") && contains_text(&shown, loading_text.as_ref()),
            "{locale}: expected mentionLoading while partial in {shown:?}"
        );
        let (users_y, room_y) = vcx.update(|window, _| {
            (
                window.find("mention-section-users").bounds().origin.y,
                window.find("mention-section-room").bounds().origin.y,
            )
        });
        assert!(
            users_y < room_y,
            "{locale}: Users section ({users_y:?}) must appear above Room Notification ({room_y:?})"
        );

        // Complete with only users: Users shown, Room Notification and Loading hidden.
        let mut complete_users = base.clone();
        complete_users.mention_candidates.targets = vec![MentionCandidatesTarget {
            room_id: "!room:example.invalid".into(),
            generation: 3,
            request_id: 3,
            query: String::new(),
            surface: MentionSurface::Main,
            completeness: MentionCandidatesCompleteness::Complete,
            candidates: vec![MentionCandidate {
                user_id: "@bob:example.invalid".into(),
                display_label: Some("Bob".into()),
                original_display_label: Some("Bob".into()),
                avatar: None,
                membership: MentionCandidateMembership::Joined,
            }],
            room_mention_allowed: RoomMentionPermission::Denied,
            failure_kind: None,
        }];
        tx.unbounded_send(BridgeMsg::State(Arc::new(complete_users)))
            .unwrap();
        settle(vcx);
        let shown = painted(vcx);
        assert!(
            exists(vcx, "mention-section-users") && contains_text(&shown, users_heading.as_ref()),
            "{locale}: expected mentionUsers when complete"
        );
        assert!(
            !exists(vcx, "mention-section-room") && !contains_text(&shown, room_heading.as_ref()),
            "{locale}: mentionRoomNotification must be hidden when room mention is denied"
        );
        assert!(
            !exists(vcx, "mention-loading") && !contains_text(&shown, loading_text.as_ref()),
            "{locale}: mentionLoading must be hidden when complete"
        );

        // Clear composer input for next locale iteration.
        vcx.update(|window, cx| {
            composer.update(cx, |c, cx| {
                c.field().update(cx, |f, cx| {
                    f.set_content(
                        gpui_kit::component::input::InputContent::new(""),
                        window,
                        cx,
                    )
                });
            });
        });
        settle(vcx);
    }
}

struct PickerHost(Entity<Store>);

impl Render for PickerHost {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div().child(emoji_picker("area9-picker", self.0.clone(), |_, _, _| {}))
    }
}

#[gpui::test]
fn emoji_picker_resize_clipped_and_save_failed_in_all_locales(cx: &mut TestAppContext) {
    let guard = LocaleGuard::lock();
    cx.update(gpui_kit::init);
    cx.executor().allow_parking();
    let dir = scratch_dir("emoji-picker");
    let (bridge, _) = Bridge::start(dir).unwrap();
    let (tx, rx) = mpsc::unbounded();
    let store = cx.new(|cx| Store::new(bridge, rx, cx));
    let (_root, vcx) = cx.add_window_view(|window, cx| {
        let view = cx.new(|_| PickerHost(store.clone()));
        Root::new(view, window, cx)
    });

    for locale in LOCALES {
        guard.set(locale);
        let mut state = signed_in_state();
        state.image_packs.load = ImagePacksLoadState::Loaded;
        state.settings.values.window.emoji_picker_size = Some([360, 460]);
        tx.unbounded_send(BridgeMsg::State(Arc::new(state.clone())))
            .unwrap();
        vcx.simulate_resize(size(px(900.), px(780.)));
        settle(vcx);

        // Resize handle always exposes composer.emojiResize; clipped & save-failed are hidden.
        let resize_label = t("composer.emojiResize");
        let shown = painted(vcx);
        assert!(
            exists(vcx, "emoji-picker-resize") && contains_text(&shown, resize_label.as_ref()),
            "{locale}: expected emojiResize {resize_label:?} in {shown:?}"
        );
        assert!(
            !exists(vcx, "emoji-picker-clipped"),
            "{locale}: emojiClipped must be hidden when picker fits the viewport"
        );
        assert!(
            !exists(vcx, "emoji-size-save-failed"),
            "{locale}: emojiSizeSaveFailed must be hidden initially"
        );

        // Narrow viewport clips 640x460 to 304x220 -> composer.emojiClipped appears.
        state.settings.values.window.emoji_picker_size = Some([640, 460]);
        tx.unbounded_send(BridgeMsg::State(Arc::new(state.clone())))
            .unwrap();
        vcx.simulate_resize(size(px(344.), px(260.)));
        settle(vcx);
        let expected_clipped = tf(
            "composer.emojiClipped",
            &[("drawn", "304×220"), ("saved", "640×460")],
        );
        let shown = painted(vcx);
        assert!(
            exists(vcx, "emoji-picker-clipped") && contains_text(&shown, expected_clipped.as_ref()),
            "{locale}: expected emojiClipped {expected_clipped:?} in {shown:?}"
        );

        // Restore wide viewport, focus resize handle and press left arrow to save size,
        // then emit StoreEvent::Failed for that RequestId -> composer.emojiSizeSaveFailed appears.
        vcx.simulate_resize(size(px(900.), px(780.)));
        settle(vcx);
        assert!(!exists(vcx, "emoji-picker-clipped"));
        let handle_center = vcx
            .update(|window, _| window.find("emoji-picker-resize").bounds())
            .center();
        vcx.simulate_mouse_down(handle_center, MouseButton::Left, Modifiers::default());
        vcx.simulate_mouse_up(handle_center, MouseButton::Left, Modifiers::default());
        settle(vcx);
        let prev = vcx.update(|_, cx| {
            store
                .read(cx)
                .bridge()
                .send(|request_id| CoreCommand::App(AppCommand::CloseFocusedContext { request_id }))
        });
        vcx.update(|window, cx| window.press("left", cx));
        settle(vcx);
        vcx.executor()
            .advance_clock(Duration::from_millis(KEYBOARD_RESIZE_COMMIT_MS));
        settle(vcx);
        let req = RequestId {
            connection_id: prev.connection_id,
            sequence: prev.sequence + 1,
        };
        tx.unbounded_send(BridgeMsg::Failed {
            request_id: req,
            failure: CoreFailure::SessionRequired,
        })
        .unwrap();
        settle(vcx);
        let expected_failed = t("composer.emojiSizeSaveFailed");
        let shown = painted(vcx);
        assert!(
            exists(vcx, "emoji-size-save-failed")
                && contains_text(&shown, expected_failed.as_ref()),
            "{locale}: expected emojiSizeSaveFailed {expected_failed:?} in {shown:?}"
        );
    }
}

struct BottomComposerHost(Entity<Composer>);

impl Render for BottomComposerHost {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .size_full()
            .flex()
            .flex_col()
            .justify_end()
            .child(self.0.clone())
    }
}

#[gpui::test]
fn emoji_picker_pointer_resize_and_keyboard_debounce(cx: &mut TestAppContext) {
    let _guard = LocaleGuard::lock();
    cx.update(gpui_kit::init);
    cx.executor().allow_parking();
    let dir = scratch_dir("emoji-resize-drag");
    let (bridge, _) = Bridge::start(dir).unwrap();
    let (tx, rx) = mpsc::unbounded();
    let store = cx.new(|cx| Store::new(bridge, rx, cx));
    let key = TimelineKey::room(
        AccountKey("@alice:example.invalid".into()),
        "!room:example.invalid",
    );
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(Bounds::new(
            point(px(0.), px(0.)),
            size(px(900.), px(780.)),
        ))),
        ..Default::default()
    };
    let window = cx.update(|cx| {
        let store = store.clone();
        let key = key.clone();
        cx.open_window(options, move |window, cx| {
            let composer = cx
                .new(|cx| Composer::new(store.clone(), key.clone(), "Message".into(), window, cx));
            let host = cx.new(|_| BottomComposerHost(composer));
            cx.new(|cx| Root::new(host, window, cx))
        })
    });
    let window = cx.foreground_executor().block_test(window).unwrap();
    let mut vcx = VisualTestContext::from_window(window.into(), cx);

    let mut state = signed_in_state();
    state.timeline.room_id = Some("!room:example.invalid".into());
    state.image_packs.load = ImagePacksLoadState::Loaded;
    state.settings.values.window.emoji_picker_size = Some([320, 340]);
    tx.unbounded_send(BridgeMsg::State(Arc::new(state.clone())))
        .unwrap();
    settle(&mut vcx);

    // Open the composer's BottomLeft-anchored emoji popover.
    vcx.update(|window, cx| window.click("emoji", cx));
    settle(&mut vcx);

    let before_bounds = vcx
        .debug_bounds("emoji-picker")
        .expect("composer emoji picker bounds");
    let handle = vcx.update(|window, _| window.find("emoji-picker-resize").bounds());
    // BottomLeft popover places the resize handle on the top-right corner.
    assert!(
        handle.center().y < before_bounds.center().y
            && handle.center().x > before_bounds.center().x,
        "composer resize handle should be at top-right: handle={handle:?} picker={before_bounds:?}"
    );

    // Fast single-step drag right 120px and up 60px outside popover bounds must grow both axes.
    let start = handle.center();
    let target = point(start.x + px(120.), start.y - px(60.));
    let seq_before = vcx.update(|_, cx| {
        store
            .read(cx)
            .bridge()
            .send(|request_id| CoreCommand::App(AppCommand::CloseFocusedContext { request_id }))
            .sequence
    });
    vcx.simulate_mouse_down(start, MouseButton::Left, Modifiers::default());
    settle(&mut vcx);
    vcx.simulate_mouse_move(target, MouseButton::Left, Modifiers::default());
    settle(&mut vcx);
    vcx.simulate_mouse_up(target, MouseButton::Left, Modifiers::default());
    settle(&mut vcx);

    let after_bounds = vcx
        .debug_bounds("emoji-picker")
        .expect("resized composer emoji picker bounds");
    assert!(
        (f32::from(after_bounds.size.width) - (f32::from(before_bounds.size.width) + 120.)).abs()
            <= 2.,
        "fast drag right 120px should grow width by 120px: before={before_bounds:?} after={after_bounds:?}"
    );
    assert!(
        (f32::from(after_bounds.size.height) - (f32::from(before_bounds.size.height) + 60.)).abs()
            <= 2.,
        "drag up 60px on upward-growing popover should grow height by 60px: before={before_bounds:?} after={after_bounds:?}"
    );
    let seq_after = vcx.update(|_, cx| {
        store
            .read(cx)
            .bridge()
            .send(|request_id| CoreCommand::App(AppCommand::CloseFocusedContext { request_id }))
            .sequence
    });
    assert_eq!(
        seq_after,
        seq_before + 2,
        "pointer drag release should dispatch exactly one UpdateSettings save"
    );

    // Rapid keyboard arrow presses are grouped into a single save after the debounce window.
    let seq_before_keys = vcx.update(|_, cx| {
        store
            .read(cx)
            .bridge()
            .send(|request_id| CoreCommand::App(AppCommand::CloseFocusedContext { request_id }))
            .sequence
    });
    vcx.update(|window, cx| {
        window.press("left", cx);
        window.press("left", cx);
        window.press("down", cx);
    });
    settle(&mut vcx);
    let seq_mid_keys = vcx.update(|_, cx| {
        store
            .read(cx)
            .bridge()
            .send(|request_id| CoreCommand::App(AppCommand::CloseFocusedContext { request_id }))
            .sequence
    });
    assert_eq!(
        seq_mid_keys,
        seq_before_keys + 1,
        "keyboard arrow keys must debounce instead of saving immediately"
    );
    vcx.executor()
        .advance_clock(Duration::from_millis(KEYBOARD_RESIZE_COMMIT_MS));
    settle(&mut vcx);
    let seq_after_keys = vcx.update(|_, cx| {
        store
            .read(cx)
            .bridge()
            .send(|request_id| CoreCommand::App(AppCommand::CloseFocusedContext { request_id }))
            .sequence
    });
    assert_eq!(
        seq_after_keys,
        seq_mid_keys + 2,
        "debounced keyboard burst must emit exactly one UpdateSettings save"
    );

    // Arrow key at the size limit is a no-op and dispatches no save.
    state.settings.values.window.emoji_picker_size = Some([640, 600]);
    tx.unbounded_send(BridgeMsg::State(Arc::new(state)))
        .unwrap();
    settle(&mut vcx);
    let seq_before_noop = vcx.update(|_, cx| {
        store
            .read(cx)
            .bridge()
            .send(|request_id| CoreCommand::App(AppCommand::CloseFocusedContext { request_id }))
            .sequence
    });
    vcx.update(|window, cx| {
        window.press("right", cx);
        window.press("up", cx);
    });
    vcx.executor()
        .advance_clock(Duration::from_millis(KEYBOARD_RESIZE_COMMIT_MS));
    settle(&mut vcx);
    let seq_after_noop = vcx.update(|_, cx| {
        store
            .read(cx)
            .bridge()
            .send(|request_id| CoreCommand::App(AppCommand::CloseFocusedContext { request_id }))
            .sequence
    });
    assert_eq!(
        seq_after_noop,
        seq_before_noop + 1,
        "arrow keys at the max size limit must not dispatch any save"
    );
}

#[gpui::test]
fn diagnostics_saving_status_in_all_locales(cx: &mut TestAppContext) {
    let guard = LocaleGuard::lock();
    cx.update(gpui_kit::init);
    cx.executor().allow_parking();
    let dir = scratch_dir("diagnostics-saving");
    let (bridge, _) = Bridge::start(dir).unwrap();
    let store = cx.new(|cx| Store::new(bridge, futures::stream::pending(), cx));
    let (_root, vcx) = cx.add_window_view(|window, cx| {
        let view = cx.new(|_| Blank);
        Root::new(view, window, cx)
    });

    for locale in LOCALES {
        guard.set(locale);
        let shared = store.clone();
        vcx.update(|window, cx| {
            diagnostics::open(shared, window, cx);
        });
        // Wait until report finishes collecting.
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        loop {
            settle(vcx);
            let shown = painted(vcx);
            if !contains_text(&shown, t("diagnostics.collecting").as_ref()) {
                break;
            }
            assert!(
                std::time::Instant::now() < deadline,
                "{locale}: diagnostics report did not finish collecting"
            );
            std::thread::sleep(Duration::from_millis(20));
        }

        let saving_text = t("diagnostics.saving");
        assert!(
            !contains_text(&painted(vcx), saving_text.as_ref()),
            "{locale}: diagnostics.saving must be hidden before saving"
        );

        // Clicking Save opens the new-path prompt (pending in TestPlatform) and shows saving status.
        vcx.update(|window, cx| window.click("diagnostics-save", cx));
        settle(vcx);
        let shown = painted(vcx);
        assert!(
            contains_text(&shown, saving_text.as_ref()),
            "{locale}: expected diagnostics.saving {saving_text:?} in {shown:?}"
        );

        // Clicking Copy while Save is in flight keeps saving status and keeps Save disabled.
        vcx.update(|window, cx| window.click("diagnostics-copy", cx));
        settle(vcx);
        let shown = painted(vcx);
        assert!(
            contains_text(&shown, saving_text.as_ref())
                && !contains_text(&shown, t("diagnostics.copied").as_ref()),
            "{locale}: Copy during save must keep diagnostics.saving visible ({shown:?})"
        );
        let save_disabled = vcx.update(|window, _| window.find("diagnostics-save").disabled());
        assert_eq!(
            save_disabled,
            Some(true),
            "{locale}: Save button must remain disabled after Copy while saving"
        );

        // Dismiss the path prompt -> saving status clears.
        vcx.simulate_new_path_selection(|_| None);
        settle(vcx);
        assert!(
            !contains_text(&painted(vcx), saving_text.as_ref()),
            "{locale}: diagnostics.saving must clear after prompt dismissal"
        );

        vcx.update(|window, cx| window.press("escape", cx));
        settle(vcx);
    }
}

#[gpui::test]
fn navigation_opening_notice_in_all_locales(cx: &mut TestAppContext) {
    let guard = LocaleGuard::lock();
    cx.update(|cx| {
        gpui_kit::init(cx);
        shortcuts::init(cx);
    });
    cx.executor().allow_parking();
    let dir = scratch_dir("navigation-opening");
    let (bridge, _) = Bridge::start(dir).unwrap();
    let (tx, rx) = mpsc::unbounded();
    let store = cx.new(|cx| Store::new(bridge, rx, cx));
    let (_root, vcx) = cx.add_window_view(|window, cx| {
        let app = cx.new(|cx| KoushiApp::new(store.clone(), None, window, cx));
        Root::new(app, window, cx)
    });

    for locale in LOCALES {
        guard.set(locale);
        let opening_text = t("navigation.opening");
        let mut state = signed_in_state();
        state.settings.values.locale.language_tag = Some(locale.into());
        state.navigation.event_navigation = EventNavigationState::Idle;
        tx.unbounded_send(BridgeMsg::State(Arc::new(state.clone())))
            .unwrap();
        settle(vcx);
        assert!(
            !exists(vcx, "navigation-opening")
                && !contains_text(&painted(vcx), opening_text.as_ref()),
            "{locale}: navigation.opening must be hidden when idle"
        );

        state.navigation.event_navigation = EventNavigationState::Opening {
            generation: 1,
            source: EventNavigationSource::Search,
        };
        tx.unbounded_send(BridgeMsg::State(Arc::new(state.clone())))
            .unwrap();
        settle(vcx);
        let shown = painted(vcx);
        assert!(
            exists(vcx, "navigation-opening") && contains_text(&shown, opening_text.as_ref()),
            "{locale}: expected navigation.opening {opening_text:?} in {shown:?}"
        );

        // Clicking Cancel dispatches CloseFocusedContext on the bridge.
        let prev = vcx.update(|_, cx| {
            store
                .read(cx)
                .bridge()
                .send(|request_id| CoreCommand::App(AppCommand::CloseFocusedContext { request_id }))
        });
        vcx.update(|window, cx| window.click("navigation-opening-cancel", cx));
        settle(vcx);
        let after = vcx.update(|_, cx| {
            store
                .read(cx)
                .bridge()
                .send(|request_id| CoreCommand::App(AppCommand::CloseFocusedContext { request_id }))
        });
        assert_eq!(
            after.sequence,
            prev.sequence + 2,
            "{locale}: clicking navigation Cancel must dispatch CloseFocusedContext"
        );

        state.navigation.event_navigation = EventNavigationState::Anchored {
            generation: 1,
            source: EventNavigationSource::Search,
        };
        tx.unbounded_send(BridgeMsg::State(Arc::new(state)))
            .unwrap();
        settle(vcx);
        assert!(
            !exists(vcx, "navigation-opening")
                && !contains_text(&painted(vcx), opening_text.as_ref()),
            "{locale}: navigation.opening must hide once anchored"
        );
    }
}
