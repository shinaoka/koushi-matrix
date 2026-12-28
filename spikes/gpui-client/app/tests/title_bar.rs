//! Title bar layout and reachability across narrow and wide windows (#2704).
//!
//! Verifies with synthetic account tabs and rooms that search, search scope,
//! Settings, Diagnostics, Add Account and account switching stay inside the
//! window without clipping or overlapping across resizes, locales and scopes.

extern crate gpui_kit as gpui;

use std::sync::{
    Arc, Mutex, MutexGuard,
    atomic::{AtomicUsize, Ordering},
};

use futures::channel::mpsc;
use gpui_kit::{
    AppContext as _, Bounds, Modifiers, MouseButton, Pixels, ScrollDelta, TestAppContext,
    VisualTestContext, Window, WindowBounds, WindowOptions,
    component::{Root, WindowExt as _},
    point, px, size,
    test::{ElementSnapshot, TestWindowExt as _},
};
#[cfg(target_os = "linux")]
use gpui_kit::{Decorations, Tiling};
use koushi_gpui_bridge::{
    Bridge, BridgeMsg,
    accounts::{
        AccountTabId, AccountTabStatus, AccountTabSummary, AccountTabsSnapshot, Accounts,
        AccountsMsg, Credentials,
    },
    state::{AppState, LocaleSettings, RoomSummary, SessionInfo, SessionState},
};
use koushi_gpui_client::{
    accounts::AccountTabs,
    i18n, settings,
    shell::{MACOS_LEADING_INSET, Shell, TestTabAction},
    shortcuts,
    store::Store,
};

static NEXT_CASE: AtomicUsize = AtomicUsize::new(1);
// `i18n::ACTIVE` is process-global; serialize tests in this binary that switch locales.
static LOCALE_LOCK: Mutex<()> = Mutex::new(());

struct LocaleGuard(#[allow(dead_code)] MutexGuard<'static, ()>);

impl LocaleGuard {
    fn acquire() -> Self {
        Self(LOCALE_LOCK.lock().unwrap_or_else(|e| e.into_inner()))
    }
}

impl Drop for LocaleGuard {
    fn drop(&mut self) {
        i18n::set_locale(&LocaleSettings {
            language_tag: Some("en".into()),
            ..Default::default()
        });
    }
}

struct TitleBarCase {
    _locale: LocaleGuard,
    accounts_tx: mpsc::UnboundedSender<AccountsMsg>,
    snapshots: mpsc::UnboundedSender<BridgeMsg>,
    tab_actions: Arc<Mutex<Vec<TestTabAction>>>,
}

impl TitleBarCase {
    fn open(
        cx: &mut TestAppContext,
        width: f32,
        height: f32,
        leading_inset: Option<f32>,
    ) -> (Self, VisualTestContext) {
        let locale = LocaleGuard::acquire();
        cx.update(|cx| {
            gpui_kit::init(cx);
            shortcuts::init(cx);
        });
        cx.executor().allow_parking();
        let id = NEXT_CASE.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!("koushi-titlebar-{id}-{}", std::process::id()));
        let (accounts, _) = Accounts::start(dir.join("accounts"), Credentials::Files).unwrap();
        let (accounts_tx, accounts_rx) = mpsc::unbounded();
        let tabs = cx.new(|cx| AccountTabs::new(accounts, accounts_rx, cx));
        let (bridge, _) = Bridge::start(dir.join("store")).unwrap();
        let (snapshots, rx) = mpsc::unbounded();
        let store = cx.new(|cx| Store::new(bridge, rx, cx));
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(Bounds::new(
                point(px(0.), px(0.)),
                size(px(width), px(height)),
            ))),
            ..Default::default()
        };
        let tab_actions = Arc::new(Mutex::new(Vec::new()));
        let window = cx.update(|cx| {
            let tabs = tabs.clone();
            let store = store.clone();
            let tab_actions = Arc::clone(&tab_actions);
            cx.open_window(options, move |window, cx| {
                let view = cx.new(|cx| {
                    let mut shell = Shell::new(tabs, None, window, cx);
                    if let Some(inset) = leading_inset {
                        shell.set_leading_inset(inset);
                    }
                    shell.set_tab_action_recorder(tab_actions);
                    shell.mount_store(AccountTabId::from_string("tab-1".into()), store, window, cx);
                    shell
                });
                cx.new(|cx| Root::new(view, window, cx))
            })
        });
        let window = cx.foreground_executor().block_test(window).unwrap();
        let mut vcx = VisualTestContext::from_window(window.into(), cx);
        draw(&mut vcx);
        (
            Self {
                _locale: locale,
                accounts_tx,
                snapshots,
                tab_actions,
            },
            vcx,
        )
    }

    fn set_tabs(&self, tabs: Vec<AccountTabSummary>, selected: &str, cx: &mut VisualTestContext) {
        self.accounts_tx
            .unbounded_send(AccountsMsg::Tabs(AccountTabsSnapshot {
                selected_tab_id: selected.to_owned(),
                tabs,
                badge_count: 0,
            }))
            .unwrap();
        draw(cx);
    }

    fn set_state(
        &self,
        signed_in: bool,
        locale: &str,
        room_name: &str,
        cx: &mut VisualTestContext,
    ) {
        let mut state = AppState::default();
        if signed_in {
            state.session = SessionState::Ready(SessionInfo {
                homeserver: "https://matrix.example.invalid".into(),
                user_id: "@alice:example.invalid".into(),
                device_id: "DEVICE".into(),
                authentication_method: Default::default(),
            });
        }
        state.settings.values.locale = LocaleSettings {
            language_tag: Some(locale.to_owned()),
            ..Default::default()
        };
        let room: RoomSummary = serde_json::from_value(serde_json::json!({
            "room_id": "!room:example.invalid",
            "display_name": room_name,
            "display_label": room_name,
            "is_dm": false,
            "unread_count": 0,
            "notification_count": 0,
            "highlight_count": 0,
            "parent_space_ids": [],
            "recency_stamp": 1_700_000_000_000u64,
        }))
        .unwrap();
        state.rooms = vec![room].into();
        state.navigation.active_room_id = Some("!room:example.invalid".into());
        self.snapshots
            .unbounded_send(BridgeMsg::State(Arc::new(state)))
            .unwrap();
        draw(cx);
    }
}

fn synthetic_tab(id: &str, name: &str, server: &str, unread: u64) -> AccountTabSummary {
    AccountTabSummary {
        id: id.to_owned(),
        account_key: Some(format!("@{id}:{server}")),
        homeserver: Some(format!("https://{server}")),
        display_name: Some(name.to_owned()),
        device_id: Some("DEVICE".into()),
        device_display_name: Some("Synthetic".into()),
        avatar_mxc_uri: None,
        avatar_source_ref: None,
        status: AccountTabStatus::Ready,
        unread_count: unread,
        invite_count: 0,
        shows_counts: true,
        hidden: false,
    }
}

fn three_ja_tabs() -> Vec<AccountTabSummary> {
    vec![
        synthetic_tab(
            "tab-1",
            "山田太郎デザイン部門",
            "matrix-one.example.invalid",
            3,
        ),
        synthetic_tab(
            "tab-2",
            "鈴木花子エンジニアリング",
            "matrix-two.example.invalid",
            0,
        ),
        synthetic_tab(
            "tab-3",
            "佐藤次郎プロジェクト管理",
            "matrix-three.example.invalid",
            12,
        ),
    ]
}

fn five_en_tabs() -> Vec<AccountTabSummary> {
    vec![
        synthetic_tab(
            "tab-1",
            "Alice Very Long Display Name",
            "homeserver-alpha.example.invalid",
            2,
        ),
        synthetic_tab(
            "tab-2",
            "Bob Operations & Engineering",
            "homeserver-beta.example.invalid",
            0,
        ),
        synthetic_tab(
            "tab-3",
            "Carol Documentation Team",
            "homeserver-gamma.example.invalid",
            9,
        ),
        synthetic_tab(
            "tab-4",
            "Dave Release Verification",
            "homeserver-delta.example.invalid",
            1,
        ),
        synthetic_tab(
            "tab-5",
            "Eve Security & Compliance",
            "homeserver-epsilon.example.invalid",
            0,
        ),
    ]
}

fn draw(cx: &mut VisualTestContext) {
    for _ in 0..3 {
        cx.run_until_parked();
        cx.update(|window, cx| window.draw(cx).clear(cx));
    }
}

fn assert_within_range(id: &str, bounds: Bounds<Pixels>, min_x: f32, max_x: f32) {
    assert!(
        bounds.left() >= px(min_x - 0.5) && bounds.right() <= px(max_x + 0.5),
        "{id} extends outside [{min_x}, {max_x}]: {bounds:?}"
    );
    assert!(
        bounds.size.width > px(0.) && bounds.size.height > px(0.),
        "{id} has zero size: {bounds:?}"
    );
}

fn assert_contained_in(
    id: &str,
    bounds: Bounds<Pixels>,
    container_id: &str,
    container: Bounds<Pixels>,
    label: &str,
) {
    assert!(
        bounds.size.width > px(0.) && bounds.size.height > px(0.),
        "{label}: {id} has zero size: {bounds:?}"
    );
    assert!(
        bounds.left() >= container.left() - px(0.5)
            && bounds.right() <= container.right() + px(0.5)
            && bounds.top() >= container.top() - px(0.5)
            && bounds.bottom() <= container.bottom() + px(0.5),
        "{label}: {id} ({bounds:?}) extends outside {container_id} ({container:?})"
    );
}

fn assert_disjoint_x(left_id: &str, left: Bounds<Pixels>, right_id: &str, right: Bounds<Pixels>) {
    assert!(
        left.right() <= right.left() + px(0.5),
        "{left_id} ({left:?}) overlaps {right_id} ({right:?})"
    );
}

fn assert_disjoint_from_window_control(
    id: &str,
    bounds: Bounds<Pixels>,
    control_id: &str,
    control: Bounds<Pixels>,
    label: &str,
) {
    assert!(
        bounds.right() <= control.left() + px(0.5) || control.right() <= bounds.left() + px(0.5),
        "{label}: {id} ({bounds:?}) overlaps window control {control_id} ({control:?})"
    );
}

const WINDOW_BUTTON_IDS: [&str; 4] = ["minimize", "maximize", "restore", "close"];

fn rendered_window_buttons(window: &Window) -> Vec<(&'static str, Bounds<Pixels>)> {
    WINDOW_BUTTON_IDS
        .into_iter()
        .filter_map(|id| {
            let snap = window.try_find(id)?;
            let bounds = snap.bounds();
            (bounds.size.width > px(0.) && bounds.size.height > px(0.)).then(|| {
                assert!(
                    snap.visible(),
                    "window control {id} is not visible: {bounds:?}"
                );
                (id, bounds)
            })
        })
        .collect()
}

struct TitleBarEnvelope {
    title_bar: Bounds<Pixels>,
    title_row: Bounds<Pixels>,
    usable_left: f32,
    usable_right: f32,
    window_buttons: Vec<(&'static str, Bounds<Pixels>)>,
}

fn title_bar_envelope(
    window: &Window,
    width: f32,
    leading_inset: f32,
    label: &str,
) -> TitleBarEnvelope {
    let title_bar_snap = window.find("title-bar");
    let title_bar = title_bar_snap.bounds();
    assert!(
        title_bar_snap.visible(),
        "{label}: title-bar is not visible at width {width}"
    );
    assert_within_range("title-bar", title_bar, 0., width);

    let title_row_snap = window.find("title-bar-row");
    let title_row = title_row_snap.bounds();
    assert!(
        title_row_snap.visible(),
        "{label}: title-bar-row is not visible at width {width}"
    );
    assert_contained_in("title-bar-row", title_row, "title-bar", title_bar, label);

    let mut usable_left = leading_inset.max(f32::from(title_row.left()));
    let mut usable_right = width.min(f32::from(title_row.right()));

    if let Some(start) = window.try_find("window-controls-start")
        && start.bounds().size.width > px(0.)
    {
        assert!(
            start.visible(),
            "{label}: window-controls-start is not visible at width {width}"
        );
        assert_contained_in(
            "window-controls-start",
            start.bounds(),
            "title-bar",
            title_bar,
            label,
        );
        assert_disjoint_x(
            "window-controls-start",
            start.bounds(),
            "title-bar-row",
            title_row,
        );
        usable_left = usable_left.max(f32::from(start.bounds().right()));
    }

    if let Some(end) = window.try_find("window-controls")
        && end.bounds().size.width > px(0.)
    {
        assert!(
            end.visible(),
            "{label}: window-controls is not visible at width {width}"
        );
        assert_contained_in(
            "window-controls",
            end.bounds(),
            "title-bar",
            title_bar,
            label,
        );
        assert_disjoint_x("title-bar-row", title_row, "window-controls", end.bounds());
        usable_right = usable_right.min(f32::from(end.bounds().left()));
    }

    let window_buttons = rendered_window_buttons(window);
    for (btn_id, btn_bounds) in &window_buttons {
        assert_contained_in(btn_id, *btn_bounds, "title-bar", title_bar, label);
        assert_disjoint_from_window_control("title-bar-row", title_row, btn_id, *btn_bounds, label);
        if btn_bounds.right() <= title_row.left() + px(0.5) {
            usable_left = usable_left.max(f32::from(btn_bounds.right()));
        } else if btn_bounds.left() >= title_row.right() - px(0.5) {
            usable_right = usable_right.min(f32::from(btn_bounds.left()));
        }
    }

    assert!(
        usable_right > usable_left,
        "{label}: empty usable title-bar range [{usable_left}, {usable_right}] at width {width}"
    );

    TitleBarEnvelope {
        title_bar,
        title_row,
        usable_left,
        usable_right,
        window_buttons,
    }
}

fn assert_control_fits_in_envelope(
    id: &str,
    snap: &ElementSnapshot,
    envelope: &TitleBarEnvelope,
    width: f32,
    label: &str,
) {
    assert!(
        snap.visible(),
        "{label}: {id} is not visible at width {width}"
    );
    assert_within_range(
        id,
        snap.bounds(),
        envelope.usable_left,
        envelope.usable_right,
    );
    assert_contained_in(
        id,
        snap.bounds(),
        "title-bar-row",
        envelope.title_row,
        label,
    );
    assert_contained_in(id, snap.bounds(), "title-bar", envelope.title_bar, label);
    for (btn_id, btn_bounds) in &envelope.window_buttons {
        assert_disjoint_from_window_control(id, snap.bounds(), btn_id, *btn_bounds, label);
    }
}

fn assert_scope_menu_in_bounds(window: &Window, width: f32, height: f32, label: &str) {
    let menu = window.find("popup-menu");
    assert!(
        menu.visible(),
        "{label}: scope menu not visible at width {width}"
    );
    assert_within_range("popup-menu", menu.bounds(), 0., width);
    assert!(
        menu.bounds().top() >= px(0.) && menu.bounds().bottom() <= px(height + 0.5),
        "{label}: popup-menu overflows vertically at {width}x{height}: {:?}",
        menu.bounds()
    );
}

fn assert_all_title_bar_controls_fit(
    cx: &mut VisualTestContext,
    width: f32,
    leading_inset: f32,
    label: &str,
) {
    cx.update(|window, _| {
        let envelope = title_bar_envelope(window, width, leading_inset, label);
        let strip = window.find("account-tabs");
        let add = window.find("add-account");
        let search = window.find("title-search");
        let scope = window.find("title-scope");
        let settings = window.find("title-settings");
        let diagnostics = window.find("title-diagnostics");

        for (id, snap) in [
            ("account-tabs", &strip),
            ("add-account", &add),
            ("title-search", &search),
            ("title-scope", &scope),
            ("title-settings", &settings),
            ("title-diagnostics", &diagnostics),
        ] {
            assert_control_fits_in_envelope(id, snap, &envelope, width, label);
        }

        // Accessible names must remain present even in compact modes.
        assert_eq!(
            search.label(),
            Some(i18n::t("workspace.search").as_ref()),
            "{label}: title-search accessible name at {width}"
        );
        assert!(
            scope.label().is_some_and(|text| !text.is_empty()),
            "{label}: title-scope accessible name missing at {width}"
        );
        assert_eq!(
            settings.label(),
            Some(i18n::t("settings.appSettings").as_ref()),
            "{label}: title-settings accessible name at {width}"
        );
        assert_eq!(
            diagnostics.label(),
            Some(i18n::t("diagnostics.open").as_ref()),
            "{label}: title-diagnostics accessible name at {width}"
        );
        assert_eq!(
            add.label(),
            Some(i18n::t("accountTabs.addAccount").as_ref()),
            "{label}: add-account accessible name at {width}"
        );

        assert_disjoint_x("account-tabs", strip.bounds(), "add-account", add.bounds());
        assert_disjoint_x("add-account", add.bounds(), "title-search", search.bounds());
        assert_disjoint_x(
            "title-search",
            search.bounds(),
            "title-scope",
            scope.bounds(),
        );
        assert_disjoint_x(
            "title-scope",
            scope.bounds(),
            "title-settings",
            settings.bounds(),
        );
        assert_disjoint_x(
            "title-settings",
            settings.bounds(),
            "title-diagnostics",
            diagnostics.bounds(),
        );
    });
}

fn assert_signed_out_title_bar_controls_fit(
    cx: &mut VisualTestContext,
    width: f32,
    leading_inset: f32,
    label: &str,
) {
    cx.update(|window, _| {
        let envelope = title_bar_envelope(window, width, leading_inset, label);
        let strip = window.find("account-tabs");
        let add = window.find("add-account");
        let diagnostics = window.find("title-diagnostics");

        for (id, snap) in [
            ("account-tabs", &strip),
            ("add-account", &add),
            ("title-diagnostics", &diagnostics),
        ] {
            assert_control_fits_in_envelope(id, snap, &envelope, width, label);
        }

        assert_disjoint_x("account-tabs", strip.bounds(), "add-account", add.bounds());
        assert_disjoint_x(
            "add-account",
            add.bounds(),
            "title-diagnostics",
            diagnostics.bounds(),
        );
    });
}

fn focus_and_press(cx: &mut VisualTestContext, target_id: &'static str, key: &str) {
    cx.update(|window, cx| {
        window.blur(cx);
    });
    draw(cx);
    for _ in 0..32 {
        cx.update(|window, cx| window.press("tab", cx));
        draw(cx);
        let focused = cx.update(|window, _| {
            window
                .try_find(target_id)
                .and_then(|snap| snap.try_focused().ok().flatten())
                .unwrap_or(false)
        });
        if focused {
            cx.update(|window, cx| window.press(key, cx));
            draw(cx);
            return;
        }
    }
    panic!("could not focus {target_id} via Tab traversal");
}

#[gpui::test]
fn title_bar_fits_across_resizes_in_ja_and_en_with_macos_inset(cx: &mut TestAppContext) {
    let (case, mut cx) = TitleBarCase::open(cx, 640., 420., Some(MACOS_LEADING_INSET));
    case.set_tabs(three_ja_tabs(), "tab-1", &mut cx);
    case.set_state(
        true,
        "ja",
        "とても長いルーム名とプロジェクト定例会議チャンネル",
        &mut cx,
    );

    // Opened directly at saved narrow size (640), then narrow -> wide -> narrow.
    for width in [640., 800., 940., 1280., 940., 800., 640.] {
        cx.simulate_resize(size(px(width), px(420.)));
        draw(&mut cx);
        assert_all_title_bar_controls_fit(&mut cx, width, MACOS_LEADING_INSET, "ja-3-tabs-macos");
    }

    // Confirm compact scope at 640px and full scope at 1280px.
    cx.update(|window, _| {
        let scope = window.find("title-scope");
        assert!(
            scope.bounds().size.width < px(40.),
            "expected compact scope button at 640px, got {:?}",
            scope.bounds()
        );
        assert_eq!(
            scope.label(),
            Some(
                format!(
                    "{}: {}",
                    i18n::t("workspace.searchScope"),
                    i18n::t("search.scopeRoom")
                )
                .as_str()
            )
        );
    });
    cx.simulate_resize(size(px(1280.), px(600.)));
    draw(&mut cx);
    cx.update(|window, _| {
        let scope = window.find("title-scope");
        assert!(
            scope.bounds().size.width > px(50.),
            "expected full scope label at 1280px, got {:?}",
            scope.bounds()
        );
    });

    // Single tab and five tabs in English with long account & room names.
    case.set_state(
        true,
        "en",
        "Quarterly Engineering Architecture Planning And Review Discussion Channel",
        &mut cx,
    );
    for (tag, tabs) in [
        ("en-1-tab", vec![five_en_tabs().remove(0)]),
        ("en-5-tabs", five_en_tabs()),
    ] {
        case.set_tabs(tabs, "tab-1", &mut cx);
        for width in [640., 800., 940., 1280., 640.] {
            cx.simulate_resize(size(px(width), px(420.)));
            draw(&mut cx);
            assert_all_title_bar_controls_fit(&mut cx, width, MACOS_LEADING_INSET, tag);
        }
    }

    // Longest search scope label ("방/다이렉트 메시지" in ko) also stays in bounds.
    case.set_tabs(three_ja_tabs(), "tab-1", &mut cx);
    case.set_state(
        true,
        "ko",
        "매우 긴 프로젝트 회의 및 공지 채널 이름",
        &mut cx,
    );
    for width in [640., 800., 940., 1280.] {
        cx.simulate_resize(size(px(width), px(420.)));
        draw(&mut cx);
        assert_all_title_bar_controls_fit(&mut cx, width, MACOS_LEADING_INSET, "ko-3-tabs-macos");
    }
}

#[gpui::test]
fn title_bar_fits_with_default_platform_chrome_across_widths(cx: &mut TestAppContext) {
    let (case, mut cx) = TitleBarCase::open(cx, 640., 420., None);
    case.set_tabs(three_ja_tabs(), "tab-1", &mut cx);
    case.set_state(
        true,
        "ja",
        "とても長いルーム名とプロジェクト定例会議チャンネル",
        &mut cx,
    );
    let min_x = if cfg!(target_os = "macos") {
        MACOS_LEADING_INSET
    } else {
        12.
    };
    for width in [640., 800., 940., 1280., 640.] {
        cx.simulate_resize(size(px(width), px(420.)));
        draw(&mut cx);
        assert_all_title_bar_controls_fit(&mut cx, width, min_x, "ja-3-tabs-default-chrome");
        #[cfg(target_os = "windows")]
        cx.update(|window, _| {
            let buttons = rendered_window_buttons(window);
            for expected in ["minimize", "maximize", "close"] {
                assert!(
                    buttons.iter().any(|(id, _)| *id == expected),
                    "expected Windows title bar button {expected} at width {width}"
                );
            }
        });
    }
}

#[cfg(target_os = "linux")]
#[gpui::test]
fn title_bar_fits_and_clears_rendered_linux_csd_window_buttons(cx: &mut TestAppContext) {
    let (case, mut cx) = TitleBarCase::open(cx, 640., 420., None);
    case.set_tabs(three_ja_tabs(), "tab-1", &mut cx);
    case.set_state(
        true,
        "ja",
        "とても長いルーム名とプロジェクト定例会議チャンネル",
        &mut cx,
    );

    // Enable Linux client-side decorations so TitleBar renders minimize/maximize/close.
    let window_handle = cx.update(|window, _| window.window_handle());
    cx.simulate_window_decorations_change(
        window_handle,
        Decorations::Client {
            tiling: Tiling::default(),
        },
    );
    draw(&mut cx);

    let assert_csd_buttons_clear = |cx: &mut VisualTestContext, width: f32, label: &str| {
        cx.update(|window, _| {
            let controls = window.find("window-controls");
            assert!(
                controls.visible() && controls.bounds().size.width >= px(100.),
                "{label}: expected rendered Linux CSD window-controls at width {width}, got {:?}",
                controls.bounds()
            );
            assert!(
                controls.bounds().left() < px(width),
                "{label}: window-controls not inside window at width {width}: {:?}",
                controls.bounds()
            );
            let buttons = rendered_window_buttons(window);
            for expected in ["minimize", "maximize", "close"] {
                let (_, btn_bounds) = buttons
                    .iter()
                    .find(|(id, _)| *id == expected)
                    .unwrap_or_else(|| {
                        panic!("{label}: missing rendered Linux CSD button {expected} at {width}")
                    });
                assert_contained_in(
                    expected,
                    *btn_bounds,
                    "window-controls",
                    controls.bounds(),
                    label,
                );
            }
            let diagnostics = window.find("title-diagnostics").bounds();
            assert!(
                diagnostics.right() <= controls.bounds().left() + px(0.5),
                "{label}: title-diagnostics ({diagnostics:?}) encroaches on window-controls ({:?})",
                controls.bounds()
            );
        });
    };

    for width in [640., 800., 940., 1280., 640.] {
        cx.simulate_resize(size(px(width), px(420.)));
        draw(&mut cx);
        assert_all_title_bar_controls_fit(&mut cx, width, 12., "linux-csd-ja-3-tabs");
        assert_csd_buttons_clear(&mut cx, width, "linux-csd-ja-3-tabs");
    }

    case.set_tabs(five_en_tabs(), "tab-1", &mut cx);
    case.set_state(
        true,
        "en",
        "Quarterly Engineering Architecture Planning And Review Discussion Channel",
        &mut cx,
    );
    for width in [640., 800., 940., 1280., 640.] {
        cx.simulate_resize(size(px(width), px(420.)));
        draw(&mut cx);
        assert_all_title_bar_controls_fit(&mut cx, width, 12., "linux-csd-en-5-tabs");
        assert_csd_buttons_clear(&mut cx, width, "linux-csd-en-5-tabs");
    }

    // Tightest Linux CSD combination: 640px, 1.5x zoom, five long tabs, and rendered window buttons.
    cx.update(|_, cx| {
        for _ in 0..3 {
            settings::zoom_in(cx);
        }
    });
    draw(&mut cx);
    assert_all_title_bar_controls_fit(&mut cx, 640., 12., "linux-csd-en-5-tabs-640-zoom-1.5x");
    assert_csd_buttons_clear(&mut cx, 640., "linux-csd-en-5-tabs-640-zoom-1.5x");

    // Rightmost title tool (next to minimize) stays clickable and scope menu fits inside window.
    cx.update(|window, cx| window.click("title-diagnostics", cx));
    draw(&mut cx);
    cx.update(|window, cx| {
        assert!(
            window.try_find("diagnostics-output").is_some(),
            "clicking title-diagnostics under Linux CSD did not open Diagnostics dialog"
        );
        window.close_all_dialogs(cx);
    });
    draw(&mut cx);

    cx.update(|window, cx| window.click("title-scope", cx));
    draw(&mut cx);
    cx.update(|window, cx| {
        assert_scope_menu_in_bounds(window, 640., 420., "linux-csd-en-5-tabs-640-zoom-1.5x");
        window.press("escape", cx);
    });
    draw(&mut cx);

    // Tiled Linux CSD (zero shadow/border inset) also fits and keeps window buttons inside title-bar.
    cx.simulate_window_decorations_change(
        window_handle,
        Decorations::Client {
            tiling: Tiling {
                top: true,
                left: true,
                bottom: true,
                right: true,
            },
        },
    );
    draw(&mut cx);
    assert_all_title_bar_controls_fit(
        &mut cx,
        640.,
        12.,
        "linux-csd-tiled-en-5-tabs-640-zoom-1.5x",
    );
    assert_csd_buttons_clear(&mut cx, 640., "linux-csd-tiled-en-5-tabs-640-zoom-1.5x");

    // Signed-out state at 640px under Linux CSD also stays inside the title row and clears buttons.
    cx.simulate_window_decorations_change(
        window_handle,
        Decorations::Client {
            tiling: Tiling::default(),
        },
    );
    case.set_state(false, "en", "", &mut cx);
    assert_signed_out_title_bar_controls_fit(&mut cx, 640., 12., "linux-csd-signed-out-640");
    assert_csd_buttons_clear(&mut cx, 640., "linux-csd-signed-out-640");
}

#[test]
#[should_panic(expected = "overlaps window control minimize")]
fn title_tool_overlapping_window_button_inside_window_fails_check() {
    let diagnostics = Bounds::new(point(px(518.), px(6.)), size(px(28.), px(32.)));
    let minimize = Bounds::new(point(px(538.), px(0.)), size(px(34.), px(44.)));
    assert_within_range("title-diagnostics", diagnostics, 12., 640.);
    assert_disjoint_from_window_control(
        "title-diagnostics",
        diagnostics,
        "minimize",
        minimize,
        "linux-csd-overlap-guard",
    );
}

#[gpui::test]
fn scope_dropdown_opens_inside_narrow_window_and_switches_all_three_scopes(
    cx: &mut TestAppContext,
) {
    let (case, mut cx) = TitleBarCase::open(cx, 640., 420., Some(MACOS_LEADING_INSET));
    case.set_tabs(three_ja_tabs(), "tab-1", &mut cx);
    case.set_state(
        true,
        "ja",
        "とても長いルーム名とプロジェクト定例会議チャンネル",
        &mut cx,
    );

    // Cycle through all three scopes at 640px (compact scope) and at 940px (full scope).
    for width in [640., 940.] {
        cx.simulate_resize(size(px(width), px(420.)));
        draw(&mut cx);
        for (item_ix, expected_key) in [
            (1_usize, "search.scopeSpace"),
            (2_usize, "search.scopeAll"),
            (0_usize, "search.scopeRoom"),
        ] {
            cx.update(|window, cx| window.click("title-scope", cx));
            draw(&mut cx);
            cx.update(|window, _| {
                let menu = window.find("popup-menu");
                assert!(menu.visible(), "scope menu not visible at width {width}");
                assert_within_range("popup-menu", menu.bounds(), 0., width);
                assert!(
                    menu.bounds().top() >= px(0.) && menu.bounds().bottom() <= px(420.5),
                    "popup-menu overflows vertically at {width}: {:?}",
                    menu.bounds()
                );
            });
            cx.update(|window, cx| window.within("popup-menu").click(item_ix, cx));
            draw(&mut cx);
            assert_all_title_bar_controls_fit(
                &mut cx,
                width,
                MACOS_LEADING_INSET,
                "after-scope-switch",
            );
            cx.update(|window, _| {
                let scope_label = window
                    .find("title-scope")
                    .label()
                    .unwrap_or_default()
                    .to_owned();
                let expected = i18n::t(expected_key);
                assert!(
                    scope_label.contains(expected.as_ref()),
                    "width={width}: expected scope label to contain {expected:?}, got {scope_label:?}"
                );
            });
        }
    }
}

#[gpui::test]
fn narrow_title_bar_actions_work_with_pointer_and_keyboard(cx: &mut TestAppContext) {
    let (case, mut cx) = TitleBarCase::open(cx, 640., 420., Some(MACOS_LEADING_INSET));
    case.set_tabs(three_ja_tabs(), "tab-1", &mut cx);
    case.set_state(true, "ja", "定例会議ルーム", &mut cx);

    // 1. Pointer: search, settings, diagnostics all open their dialogs at 640px.
    cx.update(|window, cx| window.click("title-search", cx));
    draw(&mut cx);
    cx.update(|window, cx| {
        assert!(
            window.try_find("scope-all").is_some(),
            "clicking title-search did not open Search dialog"
        );
        window.close_all_dialogs(cx);
    });
    draw(&mut cx);

    cx.update(|window, cx| window.click("title-settings", cx));
    draw(&mut cx);
    cx.update(|window, cx| {
        assert!(
            window.try_find("settings-scope").is_some(),
            "clicking title-settings did not open Settings dialog"
        );
        window.close_all_dialogs(cx);
    });
    draw(&mut cx);

    cx.update(|window, cx| window.click("title-diagnostics", cx));
    draw(&mut cx);
    cx.update(|window, cx| {
        assert!(
            window.try_find("diagnostics-output").is_some(),
            "clicking title-diagnostics did not open Diagnostics dialog"
        );
        window.close_all_dialogs(cx);
    });
    draw(&mut cx);

    // 2. Keyboard: Tab focus + Enter on search, scope, settings and diagnostics.
    focus_and_press(&mut cx, "title-search", "enter");
    cx.update(|window, cx| {
        assert!(
            window.try_find("scope-all").is_some(),
            "Enter on focused title-search did not open Search dialog"
        );
        window.close_all_dialogs(cx);
    });
    draw(&mut cx);

    focus_and_press(&mut cx, "title-scope", "enter");
    cx.update(|window, cx| {
        let menu = window.find("popup-menu");
        assert!(menu.visible());
        assert_within_range("popup-menu", menu.bounds(), 0., 640.);
        window.press("escape", cx);
    });
    draw(&mut cx);

    focus_and_press(&mut cx, "title-settings", "enter");
    cx.update(|window, cx| {
        assert!(
            window.try_find("settings-scope").is_some(),
            "Enter on focused title-settings did not open Settings dialog"
        );
        window.close_all_dialogs(cx);
    });
    draw(&mut cx);

    focus_and_press(&mut cx, "title-diagnostics", "enter");
    cx.update(|window, cx| {
        assert!(
            window.try_find("diagnostics-output").is_some(),
            "Enter on focused title-diagnostics did not open Diagnostics dialog"
        );
        window.close_all_dialogs(cx);
    });
    draw(&mut cx);

    // 3. Signed-out state at 640px still keeps diagnostics and add-account in bounds.
    case.set_state(false, "ja", "", &mut cx);
    assert_signed_out_title_bar_controls_fit(&mut cx, 640., MACOS_LEADING_INSET, "ja-signed-out");
}

#[gpui::test]
fn signed_in_compact_icon_search_mode_retains_operable_controls_and_names(cx: &mut TestAppContext) {
    let (case, mut cx) = TitleBarCase::open(cx, 640., 420., Some(MACOS_LEADING_INSET));
    case.set_tabs(three_ja_tabs(), "tab-1", &mut cx);
    case.set_state(true, "ja", "定例会議ルーム", &mut cx);
    // Zoom to 1.5x through the real Settings zoom path, triggering compact icon-only search + scope.
    cx.update(|_, cx| {
        for _ in 0..3 {
            settings::zoom_in(cx);
        }
    });
    draw(&mut cx);

    for (tag, tabs, locale, room_name) in [
        (
            "ja-3-tabs-640-zoom-1.5x",
            three_ja_tabs(),
            "ja",
            "定例会議ルーム",
        ),
        (
            "en-5-tabs-640-zoom-1.5x",
            five_en_tabs(),
            "en",
            "Quarterly Engineering Architecture Planning And Review Discussion Channel",
        ),
    ] {
        let is_five_tabs = tabs.len() == 5;
        case.set_tabs(tabs, "tab-1", &mut cx);
        case.set_state(true, locale, room_name, &mut cx);

        assert_all_title_bar_controls_fit(&mut cx, 640., MACOS_LEADING_INSET, tag);
        cx.update(|window, _| {
            let search = window.find("title-search");
            assert!(
                search.bounds().size.width < px(44.),
                "{tag}: expected compact icon-only title-search at 640px 1.5x zoom, got {:?}",
                search.bounds()
            );
            let scope = window.find("title-scope");
            assert!(
                scope.bounds().size.width < px(44.),
                "{tag}: expected compact title-scope at 640px 1.5x zoom, got {:?}",
                scope.bounds()
            );
            if is_five_tabs {
                let strip = window.find("account-tabs").bounds();
                assert!(
                    strip.size.width >= px(100.),
                    "{tag}: account-tabs strip starved at 640px 1.5x zoom: {strip:?}"
                );
                let total_tabs_width = (1..=5).fold(px(0.), |acc, idx| {
                    acc + window
                        .find(format!("account-tab-tab-{idx}"))
                        .bounds()
                        .size
                        .width
                });
                assert!(
                    total_tabs_width > strip.size.width,
                    "{tag}: expected five long tabs to overflow inside #account-tabs ({strip:?})"
                );
            }
        });

        // Pointer click on icon-only search opens Search dialog.
        cx.update(|window, cx| window.click("title-search", cx));
        draw(&mut cx);
        cx.update(|window, cx| {
            assert!(
                window.try_find("scope-all").is_some(),
                "{tag}: clicking icon-only title-search did not open Search dialog"
            );
            window.close_all_dialogs(cx);
        });
        draw(&mut cx);

        // Keyboard Tab + Enter on icon-only search opens Search dialog.
        focus_and_press(&mut cx, "title-search", "enter");
        cx.update(|window, cx| {
            assert!(
                window.try_find("scope-all").is_some(),
                "{tag}: Enter on focused icon-only title-search did not open Search dialog"
            );
            window.close_all_dialogs(cx);
        });
        draw(&mut cx);

        // Scope menu opens inside 640x420 bounds at 1.5x via pointer and switches scope.
        cx.update(|window, cx| window.click("title-scope", cx));
        draw(&mut cx);
        cx.update(|window, _| assert_scope_menu_in_bounds(window, 640., 420., tag));
        cx.update(|window, cx| window.within("popup-menu").click(1_usize, cx));
        draw(&mut cx);
        assert_all_title_bar_controls_fit(&mut cx, 640., MACOS_LEADING_INSET, tag);
        cx.update(|window, _| {
            let scope_label = window
                .find("title-scope")
                .label()
                .unwrap_or_default()
                .to_owned();
            let expected = i18n::t("search.scopeSpace");
            assert!(
                scope_label.contains(expected.as_ref()),
                "{tag}: expected scope label to contain {expected:?}, got {scope_label:?}"
            );
        });

        // Scope menu also opens inside bounds via keyboard Tab + Enter at 1.5x.
        focus_and_press(&mut cx, "title-scope", "enter");
        cx.update(|window, _| assert_scope_menu_in_bounds(window, 640., 420., tag));
        cx.update(|window, cx| window.within("popup-menu").click(0_usize, cx));
        draw(&mut cx);
        assert_all_title_bar_controls_fit(&mut cx, 640., MACOS_LEADING_INSET, tag);
    }
}

#[gpui::test]
#[should_panic(expected = "not implemented")]
fn empty_title_bar_space_still_starts_window_drag(cx: &mut TestAppContext) {
    let (case, mut cx) = TitleBarCase::open(cx, 1280., 600., Some(MACOS_LEADING_INSET));
    case.set_tabs(vec![three_ja_tabs().remove(0)], "tab-1", &mut cx);
    case.set_state(true, "ja", "定例会議ルーム", &mut cx);

    let empty_spot = cx.update(|window, _| {
        let add = window.find("add-account").bounds();
        let search = window.find("title-search").bounds();
        assert!(
            search.left() - add.right() > px(40.),
            "expected draggable space between add-account and title-search"
        );
        point((add.right() + search.left()) / 2., add.center().y)
    });

    // Hovering or clicking empty title-bar space without dragging must not start a window move.
    cx.simulate_mouse_move(empty_spot, None, Modifiers::default());
    cx.simulate_mouse_down(empty_spot, MouseButton::Left, Modifiers::default());
    cx.simulate_mouse_up(empty_spot, MouseButton::Left, Modifiers::default());
    draw(&mut cx);

    // Clicking title-search with pointer drift must not start a window drag.
    let search_center = cx.update(|window, _| window.find("title-search").bounds().center());
    let drift = point(search_center.x + px(1.), search_center.y);
    cx.simulate_mouse_down(search_center, MouseButton::Left, Modifiers::default());
    cx.simulate_mouse_move(drift, Some(MouseButton::Left), Modifiers::default());
    cx.simulate_mouse_up(drift, MouseButton::Left, Modifiers::default());
    draw(&mut cx);
    cx.update(|window, cx| {
        assert!(window.try_find("scope-all").is_some());
        window.close_all_dialogs(cx);
    });
    draw(&mut cx);

    // Dragging empty title-bar space reaches `window.start_window_move()` during the mouse move,
    // which is `unimplemented!()` on GPUI's headless test platform.
    let moved = point(empty_spot.x + px(4.), empty_spot.y);
    cx.simulate_mouse_down(empty_spot, MouseButton::Left, Modifiers::default());
    cx.simulate_mouse_move(moved, Some(MouseButton::Left), Modifiers::default());
    unreachable!("dragging empty title-bar space should reach window.start_window_move()");
}

#[gpui::test]
fn add_account_and_tab_switching_remain_reachable_at_640px(cx: &mut TestAppContext) {
    let (case, mut cx) = TitleBarCase::open(cx, 640., 420., Some(MACOS_LEADING_INSET));
    let tabs = three_ja_tabs();
    case.set_tabs(tabs.clone(), "tab-1", &mut cx);
    case.set_state(true, "ja", "定例会議ルーム", &mut cx);

    // Three tabs keep readable widths inside the horizontally scrollable strip,
    // while add-account remains completely inside the window and disjoint.
    let tab2_click = cx.update(|window, _| {
        let strip = window.find("account-tabs").bounds();
        let add = window.find("add-account");
        let tab1 = window.find("account-tab-tab-1");
        let tab2 = window.find("account-tab-tab-2");
        let tab3 = window.find("account-tab-tab-3");
        assert!(add.visible());
        assert_within_range("account-tabs", strip, MACOS_LEADING_INSET, 640.);
        assert_within_range("add-account", add.bounds(), MACOS_LEADING_INSET, 640.);
        assert_disjoint_x("account-tabs", strip, "add-account", add.bounds());
        assert_eq!(tab1.selected(), Some(true));
        assert_eq!(tab2.selected(), Some(false));
        assert!(
            tab1.bounds().size.width + tab2.bounds().size.width + tab3.bounds().size.width
                > strip.size.width,
            "expected three synthetic tabs to overflow and scroll inside #account-tabs"
        );
        // Click the visible portion of tab-2 inside the clipped strip.
        let visible_right = tab2.bounds().right().min(strip.right() - px(4.));
        assert!(
            visible_right > tab2.bounds().left() + px(4.),
            "tab-2 should be partially visible inside the strip before scrolling"
        );
        point(
            (tab2.bounds().left() + visible_right) / 2.,
            tab2.bounds().center().y,
        )
    });

    // Clicking Add Account at 640px dispatches Add (overflowing tabs do not intercept it).
    cx.update(|window, cx| window.click("add-account", cx));
    draw(&mut cx);
    assert_eq!(
        case.tab_actions.lock().unwrap().as_slice(),
        &[TestTabAction::Add]
    );

    // Clicking tab-2 dispatches Select("tab-2"), and updating the snapshot selects it.
    cx.simulate_click(tab2_click, Modifiers::default());
    draw(&mut cx);
    assert_eq!(
        case.tab_actions.lock().unwrap().last(),
        Some(&TestTabAction::Select(AccountTabId::from_string(
            "tab-2".into()
        )))
    );
    case.set_tabs(tabs.clone(), "tab-2", &mut cx);
    cx.update(|window, _| {
        assert_eq!(window.find("account-tab-tab-1").selected(), Some(false));
        assert_eq!(window.find("account-tab-tab-2").selected(), Some(true));
    });

    // Scrolling #account-tabs horizontally brings tab-3 into view so clicking it switches to tab-3.
    cx.update(|window, cx| {
        window.scroll(
            "account-tabs",
            ScrollDelta::Pixels(point(px(-320.), px(0.))),
            cx,
        );
    });
    draw(&mut cx);
    let tab3_click = cx.update(|window, _| {
        let strip = window.find("account-tabs").bounds();
        let tab3 = window.find("account-tab-tab-3").bounds();
        let visible_left = tab3.left().max(strip.left() + px(4.));
        let visible_right = tab3.right().min(strip.right() - px(4.));
        assert!(
            visible_right > visible_left + px(4.),
            "tab-3 did not scroll into #account-tabs: strip={strip:?}, tab3={tab3:?}"
        );
        point((visible_left + visible_right) / 2., tab3.center().y)
    });
    cx.simulate_click(tab3_click, Modifiers::default());
    draw(&mut cx);
    assert_eq!(
        case.tab_actions.lock().unwrap().last(),
        Some(&TestTabAction::Select(AccountTabId::from_string(
            "tab-3".into()
        )))
    );
}
