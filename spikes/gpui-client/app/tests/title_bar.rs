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
    AppContext as _, Bounds, Modifiers, MouseButton, Pixels, TestAppContext, VisualTestContext,
    Window, WindowBounds, WindowOptions,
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
    shell::{MACOS_LEADING_INSET, MORE_ACCOUNTS_BASE_WIDTH, Shell, TestTabAction},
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
        let strip = window.try_find("account-tabs");
        let add = window.find("add-account");
        let search = window.find("title-search");
        let scope = window.find("title-scope");
        let settings = window.find("title-settings");
        let diagnostics = window.find("title-diagnostics");

        if let Some(strip) = &strip {
            assert_control_fits_in_envelope("account-tabs", strip, &envelope, width, label);
        }
        for (id, snap) in [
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

        if let Some(strip) = &strip {
            assert_disjoint_x("account-tabs", strip.bounds(), "add-account", add.bounds());
        }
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

        assert_tab_rows_layout(window, &envelope, width, leading_inset, label);
    });
}

fn assert_tab_rows_layout(
    window: &Window,
    envelope: &TitleBarEnvelope,
    width: f32,
    leading_inset: f32,
    label: &str,
) {
    let strip = window.try_find("account-tabs").map(|s| s.bounds());
    let mut row1_tabs: Vec<(String, Bounds<Pixels>)> = Vec::new();
    let mut row2_tabs: Vec<(String, Bounds<Pixels>)> = Vec::new();
    for idx in 1..=20 {
        let id = format!("account-tab-tab-{idx}");
        let Some(snap) = window.try_find(id.clone()) else {
            continue;
        };
        assert!(snap.visible(), "{label}: {id} is not visible at {width}");
        let b = snap.bounds();
        if b.top() < envelope.title_bar.bottom() {
            let strip = strip.expect("row 1 tab rendered without account-tabs container");
            assert_contained_in(&id, b, "account-tabs", strip, label);
            assert_contained_in(&id, b, "title-bar-row", envelope.title_row, label);
            row1_tabs.push((id, b));
        } else {
            row2_tabs.push((id, b));
        }
    }
    row1_tabs.sort_by(|a, b| a.1.left().partial_cmp(&b.1.left()).unwrap());
    for pair in row1_tabs.windows(2) {
        assert_disjoint_x(&pair[0].0, pair[0].1, &pair[1].0, pair[1].1);
    }

    if let Some(row2_snap) = window.try_find("account-tabs-overflow-row") {
        let row2 = row2_snap.bounds();
        assert!(
            row2_snap.visible(),
            "{label}: account-tabs-overflow-row not visible at {width}"
        );
        assert_within_range("account-tabs-overflow-row", row2, 0., width);
        assert!(
            row2.top() >= envelope.title_bar.bottom() - px(0.5),
            "{label}: overflow row ({row2:?}) overlaps title-bar ({:?})",
            envelope.title_bar
        );
        row2_tabs.sort_by(|a, b| a.1.left().partial_cmp(&b.1.left()).unwrap());
        for (id, b) in &row2_tabs {
            assert_contained_in(id, *b, "account-tabs-overflow-row", row2, label);
            assert_within_range(id, *b, leading_inset, width);
        }
        for pair in row2_tabs.windows(2) {
            assert_disjoint_x(&pair[0].0, pair[0].1, &pair[1].0, pair[1].1);
        }
        if let Some(more) = window.try_find("more-accounts") {
            assert!(
                more.visible(),
                "{label}: more-accounts button not visible at {width}"
            );
            assert_contained_in(
                "more-accounts",
                more.bounds(),
                "account-tabs-overflow-row",
                row2,
                label,
            );
            assert_within_range("more-accounts", more.bounds(), leading_inset, width);
            if let Some((last_id, last_bounds)) = row2_tabs.last() {
                assert_disjoint_x(last_id, *last_bounds, "more-accounts", more.bounds());
            }
            assert_ne!(
                more.label(),
                Some(i18n::t("accountTabs.addAccount").as_ref()),
                "{label}: more-accounts must stay distinct from add-account"
            );
        }
        if let Some(content) = window.try_find("shell-content") {
            assert!(
                content.bounds().top() >= row2.bottom() - px(0.5),
                "{label}: shell-content ({:?}) overlaps overflow row ({row2:?})",
                content.bounds()
            );
        }
    } else {
        assert!(
            row2_tabs.is_empty(),
            "{label}: found tabs below title-bar without overflow row: {row2_tabs:?}"
        );
        assert!(
            envelope.title_bar.size.height <= px(44.5),
            "{label}: single-row title bar gained extra height: {:?}",
            envelope.title_bar
        );
        assert!(
            window.try_find("more-accounts").is_none(),
            "{label}: unexpected more-accounts without overflow row"
        );
    }

    // All visible tabs on both rows have equal, complete widths.
    let all_widths: Vec<(String, Pixels)> = row1_tabs
        .into_iter()
        .chain(row2_tabs)
        .map(|(id, b)| (id, b.size.width))
        .collect();
    if let Some((first_id, first_w)) = all_widths.first() {
        for (id, w) in &all_widths[1..] {
            assert!(
                (*w - *first_w).abs() <= px(0.5),
                "{label}: inconsistent tab width between {first_id} ({first_w:?}) and {id} ({w:?})"
            );
        }
    }
}

fn assert_signed_out_title_bar_controls_fit(
    cx: &mut VisualTestContext,
    width: f32,
    leading_inset: f32,
    label: &str,
) {
    cx.update(|window, _| {
        let envelope = title_bar_envelope(window, width, leading_inset, label);
        let strip = window.try_find("account-tabs");
        let add = window.find("add-account");
        let diagnostics = window.find("title-diagnostics");

        if let Some(strip) = &strip {
            assert_control_fits_in_envelope("account-tabs", strip, &envelope, width, label);
        }
        for (id, snap) in [("add-account", &add), ("title-diagnostics", &diagnostics)] {
            assert_control_fits_in_envelope(id, snap, &envelope, width, label);
        }

        if let Some(strip) = &strip {
            assert_disjoint_x("account-tabs", strip.bounds(), "add-account", add.bounds());
        }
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
                let row2 = window.find("account-tabs-overflow-row");
                assert!(row2.visible(), "{tag}: expected second row for five tabs");
                let more = window.find("more-accounts");
                assert!(
                    more.visible(),
                    "{tag}: expected more-accounts menu for five tabs at 640px 1.5x zoom"
                );
                assert_eq!(
                    more.label(),
                    Some(i18n::tf("accountTabs.moreAccounts", &[("count", "3")]).as_ref()),
                    "{tag}: unexpected overflow count in more-accounts label"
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

    // Three tabs wrap cleanly into two complete rows without horizontal clipping:
    // tab-1 on row 1, tab-2 and tab-3 complete on row 2, and add-account disjoint on row 1.
    assert_all_title_bar_controls_fit(&mut cx, 640., MACOS_LEADING_INSET, "ja-3-tabs-640");
    cx.update(|window, _| {
        let title_bar = window.find("title-bar").bounds();
        let row2 = window.find("account-tabs-overflow-row").bounds();
        let tab1 = window.find("account-tab-tab-1");
        let tab2 = window.find("account-tab-tab-2");
        let tab3 = window.find("account-tab-tab-3");
        assert_eq!(tab1.selected(), Some(true));
        assert_eq!(tab2.selected(), Some(false));
        assert_eq!(tab3.selected(), Some(false));
        assert_contained_in(
            "account-tab-tab-1",
            tab1.bounds(),
            "title-bar",
            title_bar,
            "ja-3-tabs-640",
        );
        assert_contained_in(
            "account-tab-tab-2",
            tab2.bounds(),
            "account-tabs-overflow-row",
            row2,
            "ja-3-tabs-640",
        );
        assert_contained_in(
            "account-tab-tab-3",
            tab3.bounds(),
            "account-tabs-overflow-row",
            row2,
            "ja-3-tabs-640",
        );
        assert!(window.try_find("more-accounts").is_none());
    });

    // Clicking Add Account at 640px dispatches Add (overflowing tabs do not intercept it).
    cx.update(|window, cx| window.click("add-account", cx));
    draw(&mut cx);
    assert_eq!(
        case.tab_actions.lock().unwrap().as_slice(),
        &[TestTabAction::Add]
    );

    // Clicking complete tabs directly on row 2 switches without any scrolling gesture,
    // and keeps the row count stable.
    cx.update(|window, cx| window.click("account-tab-tab-2", cx));
    draw(&mut cx);
    assert_eq!(
        case.tab_actions.lock().unwrap().last(),
        Some(&TestTabAction::Select(AccountTabId::from_string(
            "tab-2".into()
        )))
    );
    case.set_tabs(tabs.clone(), "tab-2", &mut cx);
    assert_all_title_bar_controls_fit(&mut cx, 640., MACOS_LEADING_INSET, "ja-3-tabs-640-tab-2");
    cx.update(|window, _| {
        assert_eq!(window.find("account-tab-tab-1").selected(), Some(false));
        assert_eq!(window.find("account-tab-tab-2").selected(), Some(true));
        assert!(window.try_find("account-tabs-overflow-row").is_some());
    });

    cx.update(|window, cx| window.click("account-tab-tab-3", cx));
    draw(&mut cx);
    assert_eq!(
        case.tab_actions.lock().unwrap().last(),
        Some(&TestTabAction::Select(AccountTabId::from_string(
            "tab-3".into()
        )))
    );
    case.set_tabs(tabs, "tab-3", &mut cx);
    assert_all_title_bar_controls_fit(&mut cx, 640., MACOS_LEADING_INSET, "ja-3-tabs-640-tab-3");
    cx.update(|window, _| {
        assert_eq!(window.find("account-tab-tab-3").selected(), Some(true));
        assert!(window.try_find("account-tabs-overflow-row").is_some());
    });
}

fn eight_synthetic_tabs() -> Vec<AccountTabSummary> {
    let mut tabs = vec![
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
            4,
        ),
        synthetic_tab(
            "tab-6",
            "Frank Infrastructure Reliability",
            "homeserver-zeta.example.invalid",
            0,
        ),
        synthetic_tab(
            "tab-7",
            "Grace Customer Support",
            "homeserver-eta.example.invalid",
            7,
        ),
        synthetic_tab(
            "tab-8",
            "Heidi Research & Analytics",
            "homeserver-theta.example.invalid",
            0,
        ),
    ];
    tabs[5].status = AccountTabStatus::NeedsVerification;
    tabs[6].invite_count = 3;
    tabs[7].status = AccountTabStatus::Error;
    tabs
}

#[gpui::test]
fn single_account_1066_macos_three_long_tabs_and_resize_boundaries(cx: &mut TestAppContext) {
    let (case, mut cx) = TitleBarCase::open(cx, 1066., 520., Some(MACOS_LEADING_INSET));
    case.set_state(
        true,
        "ja",
        "とても長いルーム名とプロジェクト定例会議チャンネル",
        &mut cx,
    );

    // 1. Single account stays on a single 44px row across narrow and wide widths and zoom.
    case.set_tabs(vec![three_ja_tabs().remove(0)], "tab-1", &mut cx);
    let single_row_content_top = cx.update(|window, _| {
        assert!(window.try_find("account-tabs-overflow-row").is_none());
        assert_eq!(window.find("title-bar").bounds().size.height, px(44.));
        window.find("shell-content").bounds().top()
    });
    for width in [640., 800., 1066., 1280.] {
        cx.simulate_resize(size(px(width), px(520.)));
        draw(&mut cx);
        assert_all_title_bar_controls_fit(&mut cx, width, MACOS_LEADING_INSET, "single-account");
        cx.update(|window, _| {
            assert!(
                window.try_find("account-tabs-overflow-row").is_none(),
                "single account must never wrap at width {width}"
            );
        });
    }

    let controls_w = cx.update(|window, _| rendered_window_controls_width(window));

    // 2. Three long Japanese labels at 1066 logical px with macOS insets:
    // keeping tabs compact (160px) lets all three complete tabs fit on a single 44px row
    // with full search/scope and zero clipping.
    let at_1066 = 1066. + controls_w;
    cx.simulate_resize(size(px(at_1066), px(520.)));
    draw(&mut cx);
    case.set_tabs(three_ja_tabs(), "tab-1", &mut cx);
    assert_all_title_bar_controls_fit(&mut cx, at_1066, MACOS_LEADING_INSET, "ja-3-tabs-1066");
    cx.update(|window, _| {
        let title_bar = window.find("title-bar").bounds();
        assert!(window.try_find("account-tabs-overflow-row").is_none());
        assert!(window.try_find("more-accounts").is_none());
        assert_eq!(title_bar.size.height, px(44.));
        for id in [
            "account-tab-tab-1",
            "account-tab-tab-2",
            "account-tab-tab-3",
        ] {
            assert_contained_in(
                id,
                window.find(id).bounds(),
                "title-bar",
                title_bar,
                "ja-3-tabs-1066",
            );
        }
        assert_eq!(
            window.find("shell-content").bounds().top(),
            single_row_content_top
        );
    });

    // 3. Just-overflowing (1000px macOS) wraps the third tab cleanly onto row 2 and moves
    // sidebar + conversation down together; just-fitting (1001px) collapses back to 1 row.
    let just_overflow = 1000. + controls_w;
    let just_fit = 1001. + controls_w;
    let wide = 1280. + controls_w;

    cx.simulate_resize(size(px(just_overflow), px(520.)));
    draw(&mut cx);
    assert_all_title_bar_controls_fit(
        &mut cx,
        just_overflow,
        MACOS_LEADING_INSET,
        "ja-3-tabs-just-overflow",
    );
    cx.update(|window, _| {
        let title_bar = window.find("title-bar").bounds();
        let row2 = window.find("account-tabs-overflow-row").bounds();
        let content = window.find("shell-content").bounds();
        let room_access = window.find("room-access").bounds();
        let sidebar_section = window.find("section-toggle-rooms").bounds();
        assert_contained_in(
            "account-tab-tab-1",
            window.find("account-tab-tab-1").bounds(),
            "title-bar",
            title_bar,
            "ja-3-tabs-just-overflow",
        );
        assert_contained_in(
            "account-tab-tab-2",
            window.find("account-tab-tab-2").bounds(),
            "title-bar",
            title_bar,
            "ja-3-tabs-just-overflow",
        );
        assert_contained_in(
            "account-tab-tab-3",
            window.find("account-tab-tab-3").bounds(),
            "account-tabs-overflow-row",
            row2,
            "ja-3-tabs-just-overflow",
        );
        assert!(window.try_find("more-accounts").is_none());
        assert!(
            content.top() > single_row_content_top + px(30.),
            "second row must allocate normal layout space: single={single_row_content_top:?}, two_row={:?}",
            content.top()
        );
        assert!(
            sidebar_section.top() >= row2.bottom() && room_access.top() >= row2.bottom(),
            "sidebar ({sidebar_section:?}) and conversation ({room_access:?}) must move down below row 2 ({row2:?})"
        );
    });

    // Bi-directional resize across just-overflowing <-> just-fitting <-> 1066 <-> wide.
    for (width, expect_two_rows) in [
        (just_overflow, true),
        (just_fit, false),
        (at_1066, false),
        (wide, false),
        (at_1066, false),
        (just_fit, false),
        (just_overflow, true),
        (wide, false),
    ] {
        cx.simulate_resize(size(px(width), px(520.)));
        draw(&mut cx);
        assert_all_title_bar_controls_fit(
            &mut cx,
            width,
            MACOS_LEADING_INSET,
            &format!("resize-boundary-{width}"),
        );
        cx.update(|window, _| {
            assert_eq!(
                window.try_find("account-tabs-overflow-row").is_some(),
                expect_two_rows,
                "unexpected row state at width {width}"
            );
            if !expect_two_rows {
                assert_eq!(window.find("title-bar").bounds().size.height, px(44.));
                assert_eq!(
                    window.find("shell-content").bounds().top(),
                    single_row_content_top
                );
            }
        });
    }
}

fn rendered_window_controls_width(window: &Window) -> f32 {
    let start = window
        .try_find("window-controls-start")
        .map(|s| f32::from(s.bounds().size.width))
        .unwrap_or(0.);
    let end = window
        .try_find("window-controls")
        .map(|s| f32::from(s.bounds().size.width))
        .unwrap_or(0.);
    start + end
}

#[gpui::test]
fn overflow_menu_pointer_and_keyboard_selection_exchanges_selected_and_respects_hidden(
    cx: &mut TestAppContext,
) {
    let (case, mut cx) = TitleBarCase::open(cx, 800., 520., Some(MACOS_LEADING_INSET));
    let mut tabs = eight_synthetic_tabs();
    // Mark tab-3 hidden: it must be omitted from both rows and the overflow menu unless selected.
    tabs[2].hidden = true;
    case.set_tabs(tabs.clone(), "tab-1", &mut cx);
    case.set_state(true, "en", "Architecture Review", &mut cx);

    assert_all_title_bar_controls_fit(&mut cx, 800., MACOS_LEADING_INSET, "overflow-800-en");

    // 7 visible accounts at 800px with macOS leading inset (row2_available = 690px):
    // compact 160px tabs minimize overflow on all platforms: 1 on row 1, 3 + More on row 2 (3 overflow).
    let expected_visible = ["tab-1", "tab-2", "tab-4", "tab-5"];
    let expected_overflow = ["tab-6", "tab-7", "tab-8"];
    let last_visible = "tab-5";
    let overflow_count = "3";
    let more_en = "More accounts (3)";
    let tab7_menu_idx = 1_usize;

    cx.update(|window, _| {
        assert!(window.try_find("account-tab-tab-3").is_none());
        for id in expected_visible {
            assert!(
                window.try_find(format!("account-tab-{id}")).is_some(),
                "expected {id} visible as a complete tab"
            );
        }
        for id in expected_overflow {
            assert!(
                window.try_find(format!("account-tab-{id}")).is_none(),
                "expected {id} in overflow menu"
            );
        }
        let more = window.find("more-accounts");
        assert_eq!(more.label(), Some(more_en));
    });

    // Verify row 2 uses the width below search and tools (extends into the x-range of title-search/tools).
    cx.update(|window, _| {
        let search = window.find("title-search").bounds();
        let more = window.find("more-accounts").bounds();
        assert!(
            more.right() > search.left(),
            "expected row 2 controls ({more:?}) to use width below search/tools ({search:?})"
        );
    });

    // Open the overflow menu by pointer click and inspect its items, identity, and indicators.
    cx.update(|window, cx| window.click("more-accounts", cx));
    draw(&mut cx);
    cx.update(|window, _| {
        let menu = window.find("popup-menu");
        assert!(menu.visible());
        assert_eq!(menu.label(), Some(more_en));
        assert_within_range("popup-menu", menu.bounds(), 0., 800.);
        assert!(menu.bounds().bottom() <= px(520.5));
        assert!(window.try_find("more-account-item-tab-3").is_none());
        for expected in expected_overflow {
            assert!(
                window
                    .try_find(format!("more-account-item-{expected}"))
                    .is_some(),
                "missing overflow menu item for {expected}"
            );
        }
        // Existing invite badge indicator is preserved inside the overflow menu.
        assert!(window.try_find("account-tab-invite-tab-7").is_some());
    });

    // Click tab-7 (Grace) from the overflow menu.
    cx.update(|window, cx| window.within("popup-menu").click(tab7_menu_idx, cx));
    draw(&mut cx);
    assert_eq!(
        case.tab_actions.lock().unwrap().last(),
        Some(&TestTabAction::Select(AccountTabId::from_string(
            "tab-7".into()
        )))
    );

    // Selecting tab-7 exchanges it with the last visible tab, keeping row count & overflow count stable.
    case.set_tabs(tabs.clone(), "tab-7", &mut cx);
    assert_all_title_bar_controls_fit(&mut cx, 800., MACOS_LEADING_INSET, "overflow-800-tab-7");
    cx.update(|window, _| {
        let tab7 = window.find("account-tab-tab-7");
        assert_eq!(tab7.selected(), Some(true));
        assert!(
            window
                .try_find(format!("account-tab-{last_visible}"))
                .is_none()
        );
        for id in &expected_visible[..expected_visible.len() - 1] {
            assert!(
                window.try_find(format!("account-tab-{id}")).is_some(),
                "expected {id} to remain visible after overflow selection"
            );
        }
        assert_eq!(window.find("more-accounts").label(), Some(more_en));
    });

    // Keyboard selection: Tab to more-accounts, press Enter, Down, Enter -> selects first overflow item
    // (`last_visible`, proving underlying order is preserved).
    focus_and_press(&mut cx, "more-accounts", "enter");
    cx.update(|window, _| {
        assert!(window.find("popup-menu").visible());
        assert!(
            window
                .try_find(format!("more-account-item-{last_visible}"))
                .is_some()
        );
        assert!(window.try_find("more-account-item-tab-7").is_none());
    });
    cx.update(|window, cx| window.press("down", cx));
    draw(&mut cx);
    cx.update(|window, cx| window.press("enter", cx));
    draw(&mut cx);
    assert_eq!(
        case.tab_actions.lock().unwrap().last(),
        Some(&TestTabAction::Select(AccountTabId::from_string(
            last_visible.into()
        )))
    );

    // Verify localized label in Japanese and that the rendered button width matches the
    // reserved `more_menu_width` budget (including larger two-digit counts at 1.0x and 1.5x zoom).
    case.set_state(true, "ja", "アーキテクチャ会議", &mut cx);
    cx.update(|window, _| {
        let more = window.find("more-accounts");
        assert_eq!(
            more.label(),
            Some(i18n::tf("accountTabs.moreAccounts", &[("count", overflow_count)]).as_ref())
        );
        assert!(
            (more.bounds().size.width - px(MORE_ACCOUNTS_BASE_WIDTH)).abs() <= px(0.5),
            "expected more-accounts width to match reserved budget {}, got {:?}",
            MORE_ACCOUNTS_BASE_WIDTH,
            more.bounds().size.width
        );
    });

    // Two-digit overflow count in Japanese (`他のアカウント（12）`) at 1.0x and 1.5x zoom
    // matches the exact reserved budget without overflowing row 2.
    let sixteen_tabs: Vec<AccountTabSummary> = (1..=16)
        .map(|i| {
            synthetic_tab(
                &format!("tab-{i}"),
                &format!("山田太郎アカウント{i}"),
                &format!("matrix-{i}.example.invalid"),
                i as u64 % 3,
            )
        })
        .collect();
    case.set_tabs(sixteen_tabs, "tab-1", &mut cx);
    assert_all_title_bar_controls_fit(&mut cx, 800., MACOS_LEADING_INSET, "overflow-16-ja-1x");
    cx.update(|window, _| {
        let more = window.find("more-accounts");
        assert_eq!(
            more.label(),
            Some(i18n::tf("accountTabs.moreAccounts", &[("count", "12")]).as_ref())
        );
        assert!(
            (more.bounds().size.width - px(MORE_ACCOUNTS_BASE_WIDTH)).abs() <= px(0.5),
            "1.0x ja(12) more-accounts width mismatch: {:?}",
            more.bounds().size.width
        );
    });
    cx.update(|_, cx| {
        for _ in 0..3 {
            settings::zoom_in(cx);
        }
    });
    draw(&mut cx);
    assert_all_title_bar_controls_fit(&mut cx, 800., MACOS_LEADING_INSET, "overflow-16-ja-1.5x");
    cx.update(|window, _| {
        let more = window.find("more-accounts");
        let expected_w = px(MORE_ACCOUNTS_BASE_WIDTH * 1.5);
        assert!(
            (more.bounds().size.width - expected_w).abs() <= px(0.5),
            "1.5x ja more-accounts width mismatch: expected {expected_w:?}, got {:?}",
            more.bounds().size.width
        );
    });
    cx.update(|_, cx| settings::zoom_reset(cx));
    draw(&mut cx);
    case.set_tabs(tabs.clone(), "tab-7", &mut cx);

    // Resizing wider reduces overflow count; removing accounts until everything fits collapses to 1 row.
    cx.simulate_resize(size(px(1280.), px(520.)));
    draw(&mut cx);
    assert_all_title_bar_controls_fit(&mut cx, 1280., MACOS_LEADING_INSET, "overflow-1280");
    cx.update(|window, _| {
        // At 1280px, 7 visible accounts fit completely across 2 rows (no overflow menu).
        assert!(window.try_find("account-tabs-overflow-row").is_some());
        assert!(window.try_find("more-accounts").is_none());
    });

    // Close/reduce down to 3 visible accounts at 1280px -> immediately collapses to 1 row.
    let mut reduced = tabs[..4].to_vec();
    reduced[2].hidden = true;
    case.set_tabs(reduced, "tab-1", &mut cx);
    assert_all_title_bar_controls_fit(&mut cx, 1280., MACOS_LEADING_INSET, "collapsed-1280");
    cx.update(|window, _| {
        assert!(window.try_find("account-tabs-overflow-row").is_none());
        assert_eq!(window.find("title-bar").bounds().size.height, px(44.));
    });
}

#[gpui::test]
fn tab_widths_and_row_count_stay_stable_across_hover_selection_and_unread_updates(
    cx: &mut TestAppContext,
) {
    let (case, mut cx) = TitleBarCase::open(cx, 960., 520., Some(MACOS_LEADING_INSET));
    let mut tabs = three_ja_tabs();
    tabs[0].unread_count = 0;
    tabs[1].unread_count = 0;
    tabs[2].unread_count = 0;
    case.set_tabs(tabs.clone(), "tab-1", &mut cx);
    case.set_state(true, "ja", "定例会議ルーム", &mut cx);

    let snapshot_widths = |cx: &mut VisualTestContext| {
        cx.update(|window, _| {
            let has_row2 = window.try_find("account-tabs-overflow-row").is_some();
            let widths = [1, 2, 3].map(|i| {
                window
                    .find(format!("account-tab-tab-{i}"))
                    .bounds()
                    .size
                    .width
            });
            (has_row2, widths)
        })
    };

    let (initial_row2, initial_widths) = snapshot_widths(&mut cx);
    assert!(initial_row2);

    // Hover tab-2.
    let tab2_center = cx.update(|window, _| window.find("account-tab-tab-2").bounds().center());
    cx.simulate_mouse_move(tab2_center, None, Modifiers::default());
    draw(&mut cx);
    assert_eq!(snapshot_widths(&mut cx), (initial_row2, initial_widths));

    // Switch selection to tab-3 (on row 2).
    case.set_tabs(tabs.clone(), "tab-3", &mut cx);
    assert_eq!(snapshot_widths(&mut cx), (initial_row2, initial_widths));

    // Spike unread counts and invite badges across all tabs.
    tabs[0].unread_count = 142;
    tabs[1].unread_count = 9;
    tabs[1].invite_count = 2;
    tabs[2].unread_count = 88;
    tabs[2].invite_count = 5;
    case.set_tabs(tabs, "tab-2", &mut cx);
    assert_eq!(snapshot_widths(&mut cx), (initial_row2, initial_widths));
}

#[gpui::test]
fn two_row_preserves_invite_badges_tab_context_menu_and_close_action(cx: &mut TestAppContext) {
    let (case, mut cx) = TitleBarCase::open(cx, 1066., 520., Some(MACOS_LEADING_INSET));
    let mut tabs = vec![
        synthetic_tab("tab-1", "Alice Primary", "matrix-one.example.invalid", 1),
        synthetic_tab("tab-2", "Bob Engineering", "matrix-two.example.invalid", 0),
        synthetic_tab("tab-3", "Carol Invites", "matrix-three.example.invalid", 2),
        synthetic_tab("tab-4", "Dave Signed Out", "matrix-four.example.invalid", 0),
    ];
    tabs[2].invite_count = 4;
    tabs[3].status = AccountTabStatus::SignedOut;
    case.set_tabs(tabs, "tab-1", &mut cx);
    case.set_state(true, "en", "General", &mut cx);
    assert_all_title_bar_controls_fit(&mut cx, 1066., MACOS_LEADING_INSET, "two-row-features");

    // Invite badge on row 2 tab is rendered and inside tab-3 bounds.
    cx.update(|window, _| {
        let tab3 = window.find("account-tab-tab-3").bounds();
        let invite = window.find("account-tab-invite-tab-3");
        assert!(invite.visible());
        assert_contained_in(
            "account-tab-invite-tab-3",
            invite.bounds(),
            "account-tab-tab-3",
            tab3,
            "two-row-features",
        );
    });

    // Right-clicking tab-3 on row 2 opens its account context menu.
    let tab3_center = cx.update(|window, _| window.find("account-tab-tab-3").bounds().center());
    cx.simulate_mouse_down(tab3_center, MouseButton::Right, Modifiers::default());
    cx.simulate_mouse_up(tab3_center, MouseButton::Right, Modifiers::default());
    draw(&mut cx);
    cx.update(|window, cx| {
        let menu = window.find("popup-menu");
        assert!(menu.visible(), "tab context menu on row 2 did not open");
        assert_within_range("popup-menu", menu.bounds(), 0., 1066.);
        window.press("escape", cx);
    });
    draw(&mut cx);

    // Clicking the close button on signed-out tab-4 (row 2) dispatches Close("tab-4").
    cx.update(|window, cx| window.click("close-account-tab-tab-4", cx));
    draw(&mut cx);
    assert_eq!(
        case.tab_actions.lock().unwrap().last(),
        Some(&TestTabAction::Close(AccountTabId::from_string(
            "tab-4".into()
        )))
    );
}

#[gpui::test]
fn two_row_reserves_draggable_row1_space_and_keeps_controls_non_dragging(cx: &mut TestAppContext) {
    let (case, mut cx) = TitleBarCase::open(cx, 960., 520., Some(MACOS_LEADING_INSET));
    case.set_tabs(three_ja_tabs(), "tab-1", &mut cx);
    case.set_state(true, "ja", "定例会議ルーム", &mut cx);

    let (empty_spot, tab1_center, tab3_center, search_center) = cx.update(|window, _| {
        let title_bar = window.find("title-bar").bounds();
        assert!(window.try_find("account-tabs-overflow-row").is_some());
        let add = window.find("add-account").bounds();
        let search = window.find("title-search").bounds();
        assert!(
            search.left() - add.right() >= px(12.),
            "expected draggable space on row 1 between add-account and title-search"
        );
        let gap_spot = point((add.right() + search.left()) / 2., add.center().y);
        assert!(
            gap_spot.y >= title_bar.top() && gap_spot.y <= title_bar.bottom(),
            "row-1 drag gap ({gap_spot:?}) must lie inside title-bar ({title_bar:?})"
        );
        (
            gap_spot,
            window.find("account-tab-tab-1").bounds().center(),
            window.find("account-tab-tab-3").bounds().center(),
            search.center(),
        )
    });

    // Hovering and clicking empty row-1 space without dragging must neither panic nor trigger actions.
    cx.simulate_mouse_move(empty_spot, None, Modifiers::default());
    cx.simulate_mouse_down(empty_spot, MouseButton::Left, Modifiers::default());
    cx.simulate_mouse_up(empty_spot, MouseButton::Left, Modifiers::default());
    draw(&mut cx);
    assert!(case.tab_actions.lock().unwrap().is_empty());

    // Clicking row-1 and row-2 tabs with pointer drift selects them rather than starting a window move.
    for (target_center, expected_id) in [(tab1_center, "tab-1"), (tab3_center, "tab-3")] {
        let drift = point(target_center.x + px(1.), target_center.y);
        cx.simulate_mouse_down(target_center, MouseButton::Left, Modifiers::default());
        cx.simulate_mouse_move(drift, Some(MouseButton::Left), Modifiers::default());
        cx.simulate_mouse_up(drift, MouseButton::Left, Modifiers::default());
        draw(&mut cx);
        assert_eq!(
            case.tab_actions.lock().unwrap().last(),
            Some(&TestTabAction::Select(AccountTabId::from_string(
                expected_id.into()
            )))
        );
    }

    // Clicking title-search on row 1 with pointer drift opens Search rather than starting a window move.
    let drift = point(search_center.x + px(1.), search_center.y);
    cx.simulate_mouse_down(search_center, MouseButton::Left, Modifiers::default());
    cx.simulate_mouse_move(drift, Some(MouseButton::Left), Modifiers::default());
    cx.simulate_mouse_up(drift, MouseButton::Left, Modifiers::default());
    draw(&mut cx);
    cx.update(|window, cx| {
        assert!(
            window.try_find("scope-all").is_some(),
            "clicking title-search with drift in two-row mode did not open Search dialog"
        );
        window.close_all_dialogs(cx);
    });
    draw(&mut cx);
    assert!(
        !case
            .tab_actions
            .lock()
            .unwrap()
            .contains(&TestTabAction::WindowDragMove),
        "non-drag clicks and control drifts must never trigger WindowDragMove"
    );

    // Dragging inside the unobstructed empty row-1 gap arms the title-bar drag region
    // (`!window.default_prevented()`) and reaches `TitleBar`'s `window.start_window_move()`
    // on the pointer move. On GPUI 0.3's headless `TestWindow`, `start_window_move()` is
    // `unimplemented!()`, so we catch that exact panic around the drag move (without
    // `#[should_panic]`) and verify both the recorded drag-region transition and the
    // `start_window_move()` invocation.
    let moved = point(empty_spot.x + px(4.), empty_spot.y);
    cx.simulate_mouse_down(empty_spot, MouseButton::Left, Modifiers::default());
    let drag_result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        cx.simulate_mouse_move(moved, Some(MouseButton::Left), Modifiers::default());
    }));
    let drag_moves = case
        .tab_actions
        .lock()
        .unwrap()
        .iter()
        .filter(|action| **action == TestTabAction::WindowDragMove)
        .count();
    assert_eq!(
        drag_moves, 1,
        "dragging the empty row-1 gap must invoke the unobstructed drag-region handler"
    );
    let panic_payload = drag_result.expect_err(
        "dragging the empty row-1 gap must reach TitleBar's window.start_window_move()",
    );
    let panic_msg = panic_payload
        .downcast_ref::<&str>()
        .copied()
        .or_else(|| panic_payload.downcast_ref::<String>().map(String::as_str))
        .unwrap_or("");
    assert!(
        panic_msg.contains("not implemented"),
        "expected TestWindow::start_window_move() unimplemented panic, got: {panic_msg:?}"
    );
}

#[gpui::test]
fn switching_between_signed_in_and_signed_out_accounts_at_fixed_width_updates_rows_both_ways(
    cx: &mut TestAppContext,
) {
    // Tools-mode selection-stability exception: at 1000 logical px on macOS at 1x with
    // three non-hidden accounts, signed-in accounts render full search/scope/Settings/Diagnostics
    // tools (requiring 2 rows), whereas a signed-out account renders only Diagnostics (fitting
    // all 3 tabs on 1 row). Switching among signed-in accounts keeps 2 rows and tab widths
    // stable; switching to the signed-out account collapses to 1 row, and switching back wraps
    // back to 2 rows.
    let (case, mut cx) = TitleBarCase::open(cx, 1000., 520., Some(MACOS_LEADING_INSET));
    let controls_w = cx.update(|window, _| rendered_window_controls_width(window));
    let width = 1000. + controls_w;
    cx.simulate_resize(size(px(width), px(520.)));
    draw(&mut cx);

    let mut tabs = three_ja_tabs();
    tabs[2].status = AccountTabStatus::SignedOut;

    // 1. Signed-in tab-1 -> 2 rows.
    case.set_tabs(tabs.clone(), "tab-1", &mut cx);
    case.set_state(true, "ja", "定例会議ルーム", &mut cx);
    assert_all_title_bar_controls_fit(&mut cx, width, MACOS_LEADING_INSET, "tools-switch-in-1");
    let signed_in_widths = cx.update(|window, _| {
        assert!(window.try_find("account-tabs-overflow-row").is_some());
        [1, 2, 3].map(|i| {
            window
                .find(format!("account-tab-tab-{i}"))
                .bounds()
                .size
                .width
        })
    });

    // 2. Switch to signed-in tab-2 (same Full tools mode) -> stays 2 rows with identical widths.
    case.set_tabs(tabs.clone(), "tab-2", &mut cx);
    assert_all_title_bar_controls_fit(&mut cx, width, MACOS_LEADING_INSET, "tools-switch-in-2");
    cx.update(|window, _| {
        assert!(window.try_find("account-tabs-overflow-row").is_some());
        let widths = [1, 2, 3].map(|i| {
            window
                .find(format!("account-tab-tab-{i}"))
                .bounds()
                .size
                .width
        });
        assert_eq!(widths, signed_in_widths);
    });

    // 3. Switch to signed-out tab-3 (DiagnosticsOnly) -> collapses cleanly to 1 row.
    case.set_tabs(tabs.clone(), "tab-3", &mut cx);
    case.set_state(false, "ja", "", &mut cx);
    assert_signed_out_title_bar_controls_fit(
        &mut cx,
        width,
        MACOS_LEADING_INSET,
        "tools-switch-out-3",
    );
    cx.update(|window, _| {
        let envelope = title_bar_envelope(window, width, MACOS_LEADING_INSET, "tools-switch-out-3");
        assert_tab_rows_layout(
            window,
            &envelope,
            width,
            MACOS_LEADING_INSET,
            "tools-switch-out-3",
        );
        assert!(
            window.try_find("account-tabs-overflow-row").is_none(),
            "signed-out 3 tabs at 1000px macOS must collapse to 1 row"
        );
        assert_eq!(window.find("title-bar").bounds().size.height, px(44.));
        assert_eq!(window.find("account-tab-tab-3").selected(), Some(true));
    });

    // 4. Switch back to signed-in tab-1 (Full tools) -> expands cleanly back to 2 rows.
    case.set_tabs(tabs, "tab-1", &mut cx);
    case.set_state(true, "ja", "定例会議ルーム", &mut cx);
    assert_all_title_bar_controls_fit(&mut cx, width, MACOS_LEADING_INSET, "tools-switch-back-1");
    cx.update(|window, _| {
        assert!(
            window.try_find("account-tabs-overflow-row").is_some(),
            "returning to signed-in account at 1000px macOS must return to 2 rows"
        );
        assert_eq!(window.find("account-tab-tab-1").selected(), Some(true));
    });
}

#[gpui::test]
fn widening_across_compact_to_wide_breakpoints_never_wraps_or_overflows(cx: &mut TestAppContext) {
    let (case, mut cx) = TitleBarCase::open(cx, 857., 520., Some(MACOS_LEADING_INSET));
    let controls_w = cx.update(|window, _| rendered_window_controls_width(window));

    // 1. 2 accounts at 1.15x zoom (macOS inset): widening 857 -> 858px (and resizing back)
    // keeps tabs compact on 1 row instead of wrapping a tab to row 2.
    case.set_tabs(three_ja_tabs()[..2].to_vec(), "tab-1", &mut cx);
    case.set_state(true, "ja", "定例会議ルーム", &mut cx);
    cx.update(|_, cx| settings::zoom_in(cx)); // 1.15x
    draw(&mut cx);
    for width in [
        857. + controls_w,
        858. + controls_w,
        920. + controls_w,
        858. + controls_w,
        857. + controls_w,
    ] {
        cx.simulate_resize(size(px(width), px(520.)));
        draw(&mut cx);
        assert_all_title_bar_controls_fit(
            &mut cx,
            width,
            MACOS_LEADING_INSET,
            &format!("monotonic-2-tabs-1.15x-{width}"),
        );
        cx.update(|window, _| {
            assert!(
                window.try_find("account-tabs-overflow-row").is_none(),
                "widening 2 accounts at 1.15x must stay on 1 row at width {width}"
            );
        });
    }

    // 2. 7 accounts at 1.3x zoom (macOS inset): widening 954 -> 955px (and resizing back)
    // keeps all 7 accounts visible across 2 rows with 0 overflow.
    case.set_tabs(eight_synthetic_tabs()[..7].to_vec(), "tab-1", &mut cx);
    case.set_state(true, "en", "Architecture Review", &mut cx);
    cx.update(|_, cx| settings::zoom_in(cx)); // 1.3x
    draw(&mut cx);
    for width in [
        954. + controls_w,
        955. + controls_w,
        1080. + controls_w,
        955. + controls_w,
        954. + controls_w,
    ] {
        cx.simulate_resize(size(px(width), px(520.)));
        draw(&mut cx);
        assert_all_title_bar_controls_fit(
            &mut cx,
            width,
            MACOS_LEADING_INSET,
            &format!("monotonic-7-tabs-1.3x-{width}"),
        );
        cx.update(|window, _| {
            assert!(window.try_find("account-tabs-overflow-row").is_some());
            assert!(
                window.try_find("more-accounts").is_none(),
                "widening 7 accounts at 1.3x must not push accounts into More menu at width {width}"
            );
        });
    }
}

#[gpui::test]
fn signed_out_title_bar_budgets_only_diagnostics_for_two_and_three_accounts(
    cx: &mut TestAppContext,
) {
    let (case, mut cx) = TitleBarCase::open(cx, 640., 420., Some(MACOS_LEADING_INSET));
    let controls_w = cx.update(|window, _| rendered_window_controls_width(window));
    case.set_state(false, "en", "", &mut cx);

    // 2 accounts at 640px (macOS inset, signed out): both tabs fit on a single row alongside
    // Add account, Diagnostics, and drag space.
    let w_640 = 640. + controls_w;
    cx.simulate_resize(size(px(w_640), px(420.)));
    case.set_tabs(five_en_tabs()[..2].to_vec(), "tab-1", &mut cx);
    assert_signed_out_title_bar_controls_fit(&mut cx, w_640, MACOS_LEADING_INSET, "signed-out-2");
    cx.update(|window, _| {
        let envelope = title_bar_envelope(window, w_640, MACOS_LEADING_INSET, "signed-out-2");
        assert_tab_rows_layout(
            window,
            &envelope,
            w_640,
            MACOS_LEADING_INSET,
            "signed-out-2",
        );
        assert!(
            window.try_find("account-tabs-overflow-row").is_none(),
            "signed-out 2 accounts at 640px should fit on 1 row"
        );
        assert_eq!(window.find("title-bar").bounds().size.height, px(44.));
    });

    // 3 accounts at 1066px (macOS inset, signed out): all 3 tabs fit on a single row alongside
    // Add account, Diagnostics, and drag space.
    let w_1066 = 1066. + controls_w;
    cx.simulate_resize(size(px(w_1066), px(420.)));
    case.set_tabs(three_ja_tabs(), "tab-1", &mut cx);
    assert_signed_out_title_bar_controls_fit(&mut cx, w_1066, MACOS_LEADING_INSET, "signed-out-3");
    cx.update(|window, _| {
        let envelope = title_bar_envelope(window, w_1066, MACOS_LEADING_INSET, "signed-out-3");
        assert_tab_rows_layout(
            window,
            &envelope,
            w_1066,
            MACOS_LEADING_INSET,
            "signed-out-3",
        );
        assert!(
            window.try_find("account-tabs-overflow-row").is_none(),
            "signed-out 3 accounts at 1066px should fit on 1 row"
        );
        assert_eq!(window.find("title-bar").bounds().size.height, px(44.));
    });
}

#[gpui::test]
fn overflow_menu_accessible_labels_distinguish_same_display_name_accounts(cx: &mut TestAppContext) {
    let (case, mut cx) = TitleBarCase::open(cx, 800., 520., Some(MACOS_LEADING_INSET));
    let mut tabs = eight_synthetic_tabs()[..7].to_vec();
    // Give two overflow accounts (tab-6 and tab-7) identical display name, status, and counts
    // on different homeservers so only their identity distinguishes them.
    tabs[5].display_name = Some("Alice".into());
    tabs[5].account_key = Some("@alice:alpha.example.invalid".into());
    tabs[5].homeserver = Some("https://alpha.example.invalid".into());
    tabs[5].status = AccountTabStatus::Ready;
    tabs[5].unread_count = 0;
    tabs[5].invite_count = 0;

    tabs[6].display_name = Some("Alice".into());
    tabs[6].account_key = Some("@alice:beta.example.invalid".into());
    tabs[6].homeserver = Some("https://beta.example.invalid".into());
    tabs[6].status = AccountTabStatus::Ready;
    tabs[6].unread_count = 0;
    tabs[6].invite_count = 0;

    case.set_tabs(tabs, "tab-1", &mut cx);
    case.set_state(true, "en", "General", &mut cx);
    assert_all_title_bar_controls_fit(&mut cx, 800., MACOS_LEADING_INSET, "same-name-overflow");

    cx.update(|window, cx| window.click("more-accounts", cx));
    draw(&mut cx);
    cx.update(|window, cx| {
        let menu = window.within("popup-menu");
        // Overflow items are [tab-5, tab-6, tab-7] at indices 0, 1, 2.
        let label_alpha = menu
            .find(1_usize)
            .label()
            .expect("missing accessible label for tab-6")
            .to_owned();
        let label_beta = menu
            .find(2_usize)
            .label()
            .expect("missing accessible label for tab-7")
            .to_owned();
        assert_ne!(
            label_alpha, label_beta,
            "same-name overflow accounts must have distinct accessible labels"
        );
        assert!(
            label_alpha.contains("@alice:alpha.example.invalid"),
            "expected identity in accessible label: {label_alpha:?}"
        );
        assert!(
            label_beta.contains("@alice:beta.example.invalid"),
            "expected identity in accessible label: {label_beta:?}"
        );
        window.press("escape", cx);
    });
    draw(&mut cx);
}

#[gpui::test]
fn hidden_account_selection_and_deselection_at_fixed_width(cx: &mut TestAppContext) {
    let (case, mut cx) = TitleBarCase::open(cx, 1100., 520., Some(MACOS_LEADING_INSET));
    let controls_w = cx.update(|window, _| rendered_window_controls_width(window));
    let width = 1100. + controls_w;
    cx.simulate_resize(size(px(width), px(520.)));
    draw(&mut cx);

    let mut tabs = five_en_tabs()[..4].to_vec();
    tabs[3].hidden = true;
    case.set_state(true, "en", "General", &mut cx);

    // Switching among the 3 non-hidden accounts stays on a single row with stable widths.
    let mut prev_widths = None;
    for selected in ["tab-1", "tab-2", "tab-3"] {
        case.set_tabs(tabs.clone(), selected, &mut cx);
        assert_all_title_bar_controls_fit(
            &mut cx,
            width,
            MACOS_LEADING_INSET,
            &format!("fixed-1100-{selected}"),
        );
        let widths = cx.update(|window, _| {
            assert!(window.try_find("account-tabs-overflow-row").is_none());
            assert!(window.try_find("account-tab-tab-4").is_none());
            [1, 2, 3].map(|i| {
                window
                    .find(format!("account-tab-tab-{i}"))
                    .bounds()
                    .size
                    .width
            })
        });
        if let Some(prev) = prev_widths {
            assert_eq!(widths, prev);
        }
        prev_widths = Some(widths);
    }

    // Selected-hidden-account exception: selecting the hidden 4th account adds it to the visible
    // set so it is shown as a complete tab on row 2.
    case.set_tabs(tabs.clone(), "tab-4", &mut cx);
    assert_all_title_bar_controls_fit(&mut cx, width, MACOS_LEADING_INSET, "fixed-1100-hidden");
    cx.update(|window, _| {
        assert!(window.try_find("account-tabs-overflow-row").is_some());
        assert_eq!(window.find("account-tab-tab-4").selected(), Some(true));
    });

    // Switching away from the hidden account removes it again and collapses back to 1 row.
    case.set_tabs(tabs, "tab-2", &mut cx);
    assert_all_title_bar_controls_fit(&mut cx, width, MACOS_LEADING_INSET, "fixed-1100-back");
    cx.update(|window, _| {
        assert!(window.try_find("account-tabs-overflow-row").is_none());
        assert!(window.try_find("account-tab-tab-4").is_none());
        assert_eq!(window.find("title-bar").bounds().size.height, px(44.));
    });
}

#[gpui::test]
fn narrow_zoom_and_platform_insets_keep_overflow_header_in_bounds(cx: &mut TestAppContext) {
    let (case, mut cx) = TitleBarCase::open(cx, 520., 420., Some(MACOS_LEADING_INSET));
    case.set_tabs(eight_synthetic_tabs(), "tab-8", &mut cx);
    case.set_state(true, "en", "Incident Channel", &mut cx);

    for width in [520., 640., 800., 1066., 1280., 520.] {
        cx.simulate_resize(size(px(width), px(420.)));
        draw(&mut cx);
        assert_all_title_bar_controls_fit(
            &mut cx,
            width,
            MACOS_LEADING_INSET,
            &format!("eight-tabs-macos-{width}"),
        );
        cx.update(|window, _| {
            // Selected account (tab-8) is always shown as a complete tab.
            assert_eq!(window.find("account-tab-tab-8").selected(), Some(true));
        });
    }

    // Zoom to 1.5x at 640px and verify overflow menu opens cleanly in bounds.
    cx.simulate_resize(size(px(640.), px(420.)));
    cx.update(|_, cx| {
        for _ in 0..3 {
            settings::zoom_in(cx);
        }
    });
    draw(&mut cx);
    assert_all_title_bar_controls_fit(&mut cx, 640., MACOS_LEADING_INSET, "eight-tabs-640-1.5x");
    cx.update(|window, cx| window.click("more-accounts", cx));
    draw(&mut cx);
    cx.update(|window, cx| {
        let menu = window.find("popup-menu");
        assert!(menu.visible());
        assert_within_range("popup-menu", menu.bounds(), 0., 640.);
        assert!(menu.bounds().bottom() <= px(420.5));
        window.press("escape", cx);
    });
    draw(&mut cx);
}

#[gpui::test]
fn platform_insets_keep_eight_account_overflow_header_in_bounds(cx: &mut TestAppContext) {
    let (case, mut cx) = TitleBarCase::open(cx, 640., 420., None);
    case.set_tabs(eight_synthetic_tabs(), "tab-8", &mut cx);
    case.set_state(true, "en", "Incident Channel", &mut cx);
    let min_x = if cfg!(target_os = "macos") {
        MACOS_LEADING_INSET
    } else {
        12.
    };
    #[cfg(target_os = "linux")]
    {
        let window_handle = cx.update(|window, _| window.window_handle());
        cx.simulate_window_decorations_change(
            window_handle,
            Decorations::Client {
                tiling: Tiling::default(),
            },
        );
        draw(&mut cx);
    }
    for width in [640., 800., 1066., 640.] {
        cx.simulate_resize(size(px(width), px(420.)));
        draw(&mut cx);
        assert_all_title_bar_controls_fit(
            &mut cx,
            width,
            min_x,
            &format!("eight-tabs-platform-{width}"),
        );
        cx.update(|window, _| {
            assert_eq!(window.find("account-tab-tab-8").selected(), Some(true));
        });
    }
}

fn wait_until(
    cx: &mut VisualTestContext,
    what: &str,
    mut done: impl FnMut(&mut VisualTestContext) -> bool,
) {
    let start = std::time::Instant::now();
    loop {
        draw(cx);
        if done(cx) {
            return;
        }
        assert!(
            start.elapsed() < std::time::Duration::from_secs(10),
            "timed out waiting for {what}"
        );
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
}

#[gpui::test]
fn overflow_menu_selection_and_row2_close_update_via_real_accounts_path(cx: &mut TestAppContext) {
    let _locale = LocaleGuard::acquire();
    cx.update(|cx| {
        gpui_kit::init(cx);
        shortcuts::init(cx);
    });
    cx.executor().allow_parking();

    let id = NEXT_CASE.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!(
        "koushi-titlebar-real-accounts-{id}-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();

    let seeded = [
        (
            "@acct1:alpha.example.invalid",
            "https://alpha.example.invalid",
        ),
        (
            "@acct2:beta.example.invalid",
            "https://beta.example.invalid",
        ),
        (
            "@acct3:gamma.example.invalid",
            "https://gamma.example.invalid",
        ),
        (
            "@acct4:delta.example.invalid",
            "https://delta.example.invalid",
        ),
        (
            "@acct5:epsilon.example.invalid",
            "https://epsilon.example.invalid",
        ),
        (
            "@acct6:zeta.example.invalid",
            "https://zeta.example.invalid",
        ),
        ("@acct7:eta.example.invalid", "https://eta.example.invalid"),
    ];
    Accounts::seed_saved_tabs(&dir, &seeded, Some(seeded[0].0)).unwrap();

    let (accounts, events) = Accounts::start(dir.clone(), Credentials::Files).unwrap();
    accounts.restore();
    let tabs = cx.new(|cx| AccountTabs::new(accounts, events, cx));
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(Bounds::new(
            point(px(0.), px(0.)),
            size(px(640.), px(420.)),
        ))),
        ..Default::default()
    };
    let window = cx.update(|cx| {
        let tabs = tabs.clone();
        cx.open_window(options, move |window, cx| {
            let view = cx.new(|cx| {
                let mut shell = Shell::new(tabs, None, window, cx);
                shell.set_leading_inset(MACOS_LEADING_INSET);
                shell
            });
            cx.new(|cx| Root::new(view, window, cx))
        })
    });
    let window = cx.foreground_executor().block_test(window).unwrap();
    let mut cx = VisualTestContext::from_window(window.into(), cx);
    draw(&mut cx);

    let controls_w = cx.update(|window, _| rendered_window_controls_width(window));
    let width = 640. + controls_w;
    cx.simulate_resize(size(px(width), px(420.)));
    draw(&mut cx);

    // Wait for Accounts::restore to deliver all 7 real signed-out tabs through AccountTabs -> Shell.
    wait_until(&mut cx, "7 restored real account tabs", |cx| {
        let snapshot = tabs.read_with(cx, |t, _| t.tabs().clone());
        snapshot.tabs.len() == 7
            && cx.update(|window, _| window.try_find("more-accounts").is_some())
    });

    let tab_ids: Vec<String> = tabs.read_with(&cx, |t, _| {
        t.tabs().tabs.iter().map(|tab| tab.id.clone()).collect()
    });
    assert_eq!(tab_ids.len(), 7);
    let tab_el = |ix: usize| format!("account-tab-{}", tab_ids[ix]);
    let close_el = |ix: usize| format!("close-account-tab-{}", tab_ids[ix]);
    let menu_el = |ix: usize| format!("more-account-item-{}", tab_ids[ix]);

    // At 640px macOS (signed-out, DiagnosticsOnly): row 1 has 2 tabs, row 2 has 2 tabs + More (3).
    cx.update(|window, _| {
        assert_eq!(window.find(tab_el(0)).selected(), Some(true));
        for ix in 0..4 {
            assert!(
                window.try_find(tab_el(ix)).is_some(),
                "expected tab {ix} visible"
            );
        }
        for ix in 4..7 {
            assert!(
                window.try_find(tab_el(ix)).is_none(),
                "expected tab {ix} in overflow"
            );
        }
        assert_eq!(
            window.find("more-accounts").label(),
            Some("More accounts (3)")
        );
    });

    // 1. Pointer selection from More accounts menu goes through real Accounts::select -> AccountsMsg::Tabs.
    cx.update(|window, cx| window.click("more-accounts", cx));
    draw(&mut cx);
    cx.update(|window, _| {
        assert!(window.find("popup-menu").visible());
        assert!(window.try_find(menu_el(5)).is_some());
    });
    cx.update(|window, cx| window.within("popup-menu").click(1_usize, cx));
    wait_until(&mut cx, "real selection of overflow tab 5", |cx| {
        tabs.read_with(cx, |t, _| t.tabs().selected_tab_id == tab_ids[5])
            && cx.update(|window, _| {
                window.try_find(tab_el(5)).and_then(|el| el.selected()) == Some(true)
            })
    });
    cx.update(|window, _| {
        // Tab 5 was exchanged with the last visible tab (tab 3) without reordering tabs 0..=2.
        assert!(window.try_find(tab_el(3)).is_none());
        for ix in 0..3 {
            assert!(window.try_find(tab_el(ix)).is_some());
        }
        assert_eq!(
            window.find("more-accounts").label(),
            Some("More accounts (3)")
        );
    });

    // 2. Keyboard selection from More accounts menu goes through real Accounts::select.
    focus_and_press(&mut cx, "more-accounts", "enter");
    cx.update(|window, _| {
        assert!(window.find("popup-menu").visible());
        assert!(window.try_find(menu_el(3)).is_some());
    });
    cx.update(|window, cx| window.press("down", cx));
    draw(&mut cx);
    cx.update(|window, cx| window.press("enter", cx));
    wait_until(&mut cx, "real keyboard selection of tab 3", |cx| {
        tabs.read_with(cx, |t, _| t.tabs().selected_tab_id == tab_ids[3])
            && cx.update(|window, _| {
                window.try_find(tab_el(3)).and_then(|el| el.selected()) == Some(true)
            })
    });

    // 3. Closing a row-2 tab goes through real Accounts::close -> remove_signed_out_tab -> AccountsMsg::Tabs.
    cx.update(|window, cx| window.click(close_el(2), cx));
    wait_until(&mut cx, "real close of row-2 tab 2", |cx| {
        let snapshot = tabs.read_with(cx, |t, _| t.tabs().clone());
        snapshot.tabs.len() == 6
            && snapshot.tabs.iter().all(|tab| tab.id != tab_ids[2])
            && cx.update(|window, _| {
                window.find("more-accounts").label() == Some("More accounts (2)")
            })
    });

    // 4. Close remaining row-2 tabs until 2 remain -> collapses back to 1 row via real updates.
    for remaining in (2..6).rev() {
        let candidate_ids: Vec<String> = tabs.read_with(&cx, |t, _| {
            t.tabs().tabs.iter().map(|tab| tab.id.clone()).collect()
        });
        let close_id = cx.update(|window, _| {
            let title_bar_bottom = window.find("title-bar").bounds().bottom();
            candidate_ids
                .into_iter()
                .map(|id| format!("close-account-tab-{id}"))
                .find(|el_id| {
                    window
                        .try_find(el_id.clone())
                        .is_some_and(|el| el.bounds().top() >= title_bar_bottom - px(0.5))
                })
                .expect("expected a visible row-2 close button")
        });
        cx.update(|window, cx| window.click(close_id, cx));
        wait_until(
            &mut cx,
            &format!("real close down to {remaining} tabs"),
            |cx| tabs.read_with(cx, |t, _| t.tabs().tabs.len() == remaining),
        );
    }
    wait_until(
        &mut cx,
        "collapse to single row with 2 signed-out tabs",
        |cx| {
            cx.update(|window, _| {
                window.try_find("account-tabs-overflow-row").is_none()
                    && window.try_find("more-accounts").is_none()
                    && window.find("title-bar").bounds().size.height == px(44.)
            })
        },
    );

    tabs.update(&mut cx, |t, _| {
        t.shutdown();
    });
    let _ = std::fs::remove_dir_all(&dir);
}
