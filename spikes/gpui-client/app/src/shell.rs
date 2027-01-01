//! The window: the title bar with the account tabs, and the shown account
//! under it. Each account gets views of its own, made when its tab is shown and
//! dropped when another one is, so nothing of one account can linger in another.

use gpui_kit::base::TestTextExt as _;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    component::{
        ActiveTheme as _, Icon, IconName, Sizable as _, Size, TitleBar, WindowExt as _,
        button::{Button, ButtonVariants as _},
        h_flex,
        menu::{ContextMenuExt as _, DropdownMenu as _, PopupMenuItem},
        spinner::Spinner,
        tooltip::Tooltip,
        v_flex,
    },
    *,
};
use koushi_gpui_bridge::{
    accounts::{AccountTabId, AccountTabStatus as Status, AccountTabSummary, Banner},
    protocol::{AccountEvent, CoreEvent, RequestId},
};

use crate::{
    Login,
    accounts::{AccountTabs, AccountsEvent, server_name, tab_label},
    app::KoushiApp,
    assistants, avatar,
    i18n::{t, tf},
    notification_permission::CONSEQUENCES,
    notifications, settings,
    store::{Store, StoreEvent},
    theme, updates,
};

const HEIGHT: f32 = 44.;
const OVERFLOW_ROW_HEIGHT: f32 = 38.;
pub const MACOS_LEADING_INSET: f32 = 96.;
const DEFAULT_LEADING_INSET: f32 = 12.;
const RIGHT_PADDING: f32 = 14.;
const WINDOW_BORDER_WIDTH: f32 = 1.;
const WINDOW_CONTROL_WIDTH: f32 = 34.;
const ADD_ACCOUNT_WIDTH: f32 = 32.;
const TAB_GAP: f32 = 5.;
const WIDE_TAB_MAX_WIDTH: f32 = 190.;
const COMPACT_TAB_MAX_WIDTH: f32 = 160.;
const WIDE_MIN_DRAG_SPACE: f32 = 24.;
const NARROW_MIN_DRAG_SPACE: f32 = 12.;
pub const MORE_ACCOUNTS_BASE_WIDTH: f32 = 188.;
const DIAGNOSTICS_ONLY_BASE_WIDTH: f32 = 24.;
const DIAGNOSTICS_ONLY_PADDING: f32 = 16.;
const MAX_TOOLS_FULL: f32 = 740.;
const FULL_SCOPE_MIN_TOOLS: f32 = 340.;
const SCOPE_MAX_WIDTH: f32 = 160.;
const FIELD_SEARCH_MIN_TOOLS: f32 = 200.;
const ICON_TOOLS_MIN: f32 = 120.;

/// Which trailing tool controls are actually rendered on row 1 of the title bar.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum TitleToolsMode {
    /// No account view is mounted yet.
    None,
    /// Signed-out / unusable account view: only the Diagnostics button is shown.
    DiagnosticsOnly,
    /// Signed-in account view: search, scope, Settings, and Diagnostics are shown.
    Full,
}

/// Responsive width budget for the title bar header, derived from the window's
/// current viewport width, text zoom scale, platform insets, rendered tool
/// controls, and visible account tabs.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct TitleBarLayout {
    pub tab_width: f32,
    pub row_gap: f32,
    pub row2_gap: f32,
    pub tools_width: f32,
    pub tools_gap: f32,
    pub scope_max_width: f32,
    pub compact_scope: bool,
    pub compact_search: bool,
    pub row1_count: usize,
    pub row2_count: usize,
    pub overflow_count: usize,
    pub more_menu_width: f32,
}

fn fit_count(budget: f32, tab_width: f32, gap: f32) -> usize {
    if tab_width <= 0. || budget + 1e-3 < tab_width {
        return 0;
    }
    ((budget + gap + 1e-3) / (tab_width + gap)).floor() as usize
}

fn strip_width_for_tabs(count: usize, tab_width: f32) -> f32 {
    if count == 0 {
        ADD_ACCOUNT_WIDTH
    } else {
        count as f32 * tab_width + (count - 1) as f32 * TAB_GAP + TAB_GAP + ADD_ACCOUNT_WIDTH
    }
}

#[allow(clippy::too_many_arguments)]
fn compute_candidate(
    available: f32,
    row2_available: f32,
    scale: f32,
    visible_tabs: usize,
    tools_mode: TitleToolsMode,
    row_gap: f32,
    extra_drag: f32,
    preferred_tab_width: f32,
) -> TitleBarLayout {
    let usable = (available - row_gap).max(0.);
    let (tools_width, tools_gap, compact_scope, compact_search) = match tools_mode {
        TitleToolsMode::None => (0., 8., false, false),
        TitleToolsMode::DiagnosticsOnly => (
            (DIAGNOSTICS_ONLY_BASE_WIDTH * scale + DIAGNOSTICS_ONLY_PADDING).min(usable),
            8.,
            false,
            false,
        ),
        TitleToolsMode::Full => {
            let strip_desired = (strip_width_for_tabs(visible_tabs.max(1), preferred_tab_width)
                + extra_drag)
                .min(usable);
            let strip_min = if visible_tabs <= 1 {
                (strip_width_for_tabs(1, preferred_tab_width) + extra_drag).min(usable * 0.48)
            } else {
                (260. * scale).min(usable * 0.50)
            };
            let max_tools_for_strip = (usable - strip_min).max(0.);
            let icon_floor = (ICON_TOOLS_MIN * scale).min(usable);
            let max_tools = MAX_TOOLS_FULL * scale;
            let leftover = (usable - strip_desired).max(0.);
            let tools_target = if leftover >= FULL_SCOPE_MIN_TOOLS * scale {
                leftover
            } else {
                (usable * 0.46).max(leftover)
            };
            let tools_width = tools_target
                .min(max_tools_for_strip)
                .min(max_tools)
                .max(icon_floor);
            let effective_tools = tools_width / scale;
            let compact_scope = effective_tools < FULL_SCOPE_MIN_TOOLS;
            let compact_search = effective_tools < FIELD_SEARCH_MIN_TOOLS;
            let tools_gap = if compact_scope { 6. } else { 8. };
            (tools_width, tools_gap, compact_scope, compact_search)
        }
    };

    let row1_strip_budget = (usable - tools_width).max(0.);
    let row1_tabs_budget = (row1_strip_budget - ADD_ACCOUNT_WIDTH - TAB_GAP - extra_drag).max(0.);

    let mut tab_width = if visible_tabs <= 1 && row1_tabs_budget > 0. {
        preferred_tab_width.min(row1_tabs_budget)
    } else {
        preferred_tab_width.min(row2_available).max(0.)
    };
    let mut more_menu_width = (MORE_ACCOUNTS_BASE_WIDTH * scale).min(row2_available);
    let mut row2_gap = TAB_GAP;

    let row1_cap = fit_count(row1_tabs_budget, tab_width, TAB_GAP);
    let row2_cap_full = fit_count(row2_available, tab_width, TAB_GAP);

    let (row1_count, row2_count, overflow_count) = if visible_tabs <= row1_cap {
        (visible_tabs, 0, 0)
    } else if visible_tabs <= row1_cap + row2_cap_full {
        (row1_cap, visible_tabs - row1_cap, 0)
    } else {
        let mut row2_cap_more = fit_count(
            (row2_available - more_menu_width - TAB_GAP).max(0.),
            tab_width,
            TAB_GAP,
        );
        if row1_cap == 0 && row2_cap_more == 0 && visible_tabs > 0 && row2_available > 0. {
            // Keep the selected account visible with a positive width even in
            // degenerate ultra-narrow viewports (`row2_available <= TAB_GAP`).
            if row2_available > TAB_GAP {
                let half = (row2_available - TAB_GAP) * 0.5;
                tab_width = half;
                more_menu_width = half;
            } else {
                row2_gap = 0.;
                let half = row2_available * 0.5;
                tab_width = half;
                more_menu_width = row2_available - half;
            }
            row2_cap_more = 1;
        }
        let shown = (row1_cap + row2_cap_more).min(visible_tabs);
        let r1 = row1_cap.min(shown);
        let r2 = shown - r1;
        (r1, r2, visible_tabs - shown)
    };

    TitleBarLayout {
        tab_width,
        row_gap,
        row2_gap,
        tools_width,
        tools_gap,
        scope_max_width: SCOPE_MAX_WIDTH * scale,
        compact_scope,
        compact_search,
        row1_count,
        row2_count,
        overflow_count,
        more_menu_width,
    }
}

impl TitleBarLayout {
    /// Computes the signed-in title bar allocation for `row1_available_width`
    /// and `row2_available_width`.
    #[cfg(test)]
    pub(crate) fn compute(
        row1_available_width: f32,
        row2_available_width: f32,
        scale: f32,
        visible_tabs: usize,
    ) -> Self {
        Self::compute_for_tools(
            row1_available_width,
            row2_available_width,
            scale,
            visible_tabs,
            TitleToolsMode::Full,
        )
    }

    /// Computes the title bar allocation for `row1_available_width` (first row
    /// width minus platform leading inset, window controls, and right padding),
    /// `row2_available_width` (second row width below search, tools, and window
    /// controls), and the actually rendered `tools_mode`.
    ///
    /// Widening the window is monotonic in `(has_second_row, overflow_count)`:
    /// gaps and drag space ramp smoothly, and tabs stay at `COMPACT_TAB_MAX_WIDTH`
    /// (`160px`) whenever widening to `WIDE_TAB_MAX_WIDTH` (`190px`) would add
    /// a second row or push accounts into the overflow menu.
    pub(crate) fn compute_for_tools(
        row1_available_width: f32,
        row2_available_width: f32,
        scale: f32,
        visible_tabs: usize,
        tools_mode: TitleToolsMode,
    ) -> Self {
        let scale = scale.max(0.5);
        let available = row1_available_width.max(0.);
        let row2_available = row2_available_width.max(0.);
        let effective = available / scale;
        let row_gap = if tools_mode == TitleToolsMode::None {
            0.
        } else {
            let t_gap = ((effective - 580.) / 40.).clamp(0., 1.);
            (8. + 4. * t_gap).min(available)
        };
        let t_drag = ((effective - 620.) / 60.).clamp(0., 1.);
        let min_drag_space =
            NARROW_MIN_DRAG_SPACE + (WIDE_MIN_DRAG_SPACE - NARROW_MIN_DRAG_SPACE) * t_drag;
        let extra_drag = (min_drag_space - row_gap).max(0.);

        let compact = compute_candidate(
            available,
            row2_available,
            scale,
            visible_tabs,
            tools_mode,
            row_gap,
            extra_drag,
            COMPACT_TAB_MAX_WIDTH,
        );
        if effective < 650. {
            return compact;
        }
        let wide = compute_candidate(
            available,
            row2_available,
            scale,
            visible_tabs,
            tools_mode,
            row_gap,
            extra_drag,
            WIDE_TAB_MAX_WIDTH,
        );
        let wide_rank = (wide.has_second_row(), wide.overflow_count);
        let compact_rank = (compact.has_second_row(), compact.overflow_count);
        if wide_rank <= compact_rank {
            wide
        } else {
            compact
        }
    }

    pub(crate) fn has_second_row(&self) -> bool {
        self.row2_count > 0 || self.overflow_count > 0
    }

    #[cfg(test)]
    pub(crate) fn row_count(&self) -> usize {
        if self.has_second_row() { 2 } else { 1 }
    }
}

/// How visible accounts are distributed across row 1, row 2, and the overflow
/// menu, preserving the underlying account order.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct TabPartition {
    pub row1: Vec<usize>,
    pub row2: Vec<usize>,
    pub overflow: Vec<usize>,
}

/// Partitions `total` visible accounts into row 1, row 2, and the overflow
/// menu. If `selected` falls outside the visible set, it is exchanged with the
/// last visible tab without changing the underlying order of the remaining
/// accounts.
pub(crate) fn partition_tabs(
    total: usize,
    selected: Option<usize>,
    row1_count: usize,
    row2_count: usize,
) -> TabPartition {
    let visible_cap = (row1_count + row2_count).min(total);
    let mut visible: Vec<usize> = (0..visible_cap).collect();
    if let Some(sel) = selected
        && sel < total
        && sel >= visible_cap
        && let Some(last) = visible.last_mut()
    {
        *last = sel;
    }
    let overflow: Vec<usize> = (0..total).filter(|ix| !visible.contains(ix)).collect();
    let split = row1_count.min(visible.len());
    let row2 = visible.split_off(split);
    TabPartition {
        row1: visible,
        row2,
        overflow,
    }
}

/// Filters `tabs` using the existing hidden-account rule (`!tab.hidden || tab.id == selected_id`)
/// and returns the selected account's index in the visible slice.
///
/// Switching among non-hidden accounts with the same [`TitleToolsMode`] at a
/// fixed width keeps `visible.len()` and `tools_mode` invariant, so
/// `TitleBarLayout` preserves tab widths and row count.
///
/// Documented exceptions where row count can legitimately change on selection
/// at a fixed width:
/// 1. Hidden-account rule: selecting a hidden account temporarily adds it to
///    the visible set (which can wrap from one row to two if the extra tab
///    overflows row 1), and switching away from a hidden account removes it
///    again and collapses back to one row as soon as the remaining visible tabs
///    fit.
/// 2. Tools-mode change: switching between a signed-in account rendering full
///    tools ([`TitleToolsMode::Full`]) and a signed-out/unusable account
///    rendering only Diagnostics ([`TitleToolsMode::DiagnosticsOnly`]) changes
///    the trailing row-1 tools budget (for example, at 1000 logical px on macOS
///    at 1x with three non-hidden accounts, full tools take two rows while
///    Diagnostics-only collapses to one row, and returning to a signed-in
///    account wraps back to two rows).
fn visible_tabs_and_selected<'a>(
    tabs: &'a [AccountTabSummary],
    selected_id: &str,
) -> (Vec<&'a AccountTabSummary>, Option<usize>) {
    let visible: Vec<&'a AccountTabSummary> = tabs
        .iter()
        .filter(|tab| !tab.hidden || tab.id == selected_id)
        .collect();
    let selected = visible.iter().position(|tab| tab.id == selected_id);
    (visible, selected)
}

fn client_frame_horizontal_inset(window: &Window) -> f32 {
    match window.window_decorations() {
        Decorations::Server => 0.,
        Decorations::Client { tiling } => {
            let paddings = gpui_kit::component::window_paddings(window);
            let left_border = if tiling.left { 0. } else { WINDOW_BORDER_WIDTH };
            let right_border = if tiling.right {
                0.
            } else {
                WINDOW_BORDER_WIDTH
            };
            f32::from(paddings.left) + left_border + f32::from(paddings.right) + right_border
        }
    }
}

fn supported_window_control_count(
    buttons: [Option<WindowButton>; gpui_kit::MAX_BUTTONS_PER_SIDE],
    supported: WindowControls,
) -> usize {
    buttons
        .into_iter()
        .flatten()
        .filter(|button| match button {
            WindowButton::Minimize => supported.minimize,
            WindowButton::Maximize => supported.maximize,
            WindowButton::Close => true,
        })
        .count()
}

fn window_controls_width(window: &Window, cx: &App) -> f32 {
    if cfg!(target_os = "macos") || cfg!(target_family = "wasm") {
        return 0.;
    }
    #[cfg(target_os = "linux")]
    {
        if !matches!(window.window_decorations(), Decorations::Client { .. }) {
            return 0.;
        }
        let layout = cx
            .button_layout()
            .unwrap_or_else(WindowButtonLayout::linux_default);
        let supported = window.window_controls();
        let count = supported_window_control_count(layout.left, supported)
            + supported_window_control_count(layout.right, supported);
        count as f32 * WINDOW_CONTROL_WIDTH
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = cx;
        let supported = window.window_controls();
        let count = supported_window_control_count(
            [
                Some(WindowButton::Minimize),
                Some(WindowButton::Maximize),
                Some(WindowButton::Close),
            ],
            supported,
        );
        count as f32 * WINDOW_CONTROL_WIDTH
    }
}

/// What to do once the tab it belongs to is shown.
enum Next {
    Open(Banner),
    Settings,
    SignOut,
    SignOutAndRemove,
}

/// State of a single confirmed "Sign out and remove" logout request on the
/// shown tab. Tied to that one `RequestId` on `Shown::store`, so a failed or
/// superseded logout can never leave a mark behind for a later plain sign-out.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum RemoveAfterLogout {
    /// Waiting for `AccountEvent::LoggedOut { request_id }` or
    /// `StoreEvent::Failed { request_id }` from Core.
    InFlight {
        request_id: RequestId,
        /// `Tabs` reported `SignedOut` before `LoggedOut` arrived; hold off
        /// re-opening the sign-in form until this request settles.
        saw_signed_out: bool,
    },
    /// Core confirmed `LoggedOut` for this request; waiting for `Tabs` to
    /// reflect `SignedOut` before closing the tab.
    Confirmed,
    /// `Accounts::close` has already been dispatched for this tab.
    Closing,
}

struct Shown {
    tab: AccountTabId,
    signed_out: bool,
    store: Entity<Store>,
    app: Entity<KoushiApp>,
    remove_after_logout: Option<RemoveAfterLogout>,
    _observe_store: Subscription,
    _store_events: Subscription,
}

#[cfg(feature = "local-qa")]
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TestTabAction {
    Add,
    Select(AccountTabId),
    Close(AccountTabId),
    /// A left-button drag started in unobstructed row-1 title-bar space (where
    /// no child control prevented default) and moved to trigger `TitleBar`'s
    /// `window.start_window_move()` path.
    WindowDragMove,
}

pub struct Shell {
    tabs: Entity<AccountTabs>,
    shown: Option<Shown>,
    /// Prefills the first sign-in form.
    login: Option<Login>,
    next: Option<(AccountTabId, Next)>,
    #[cfg(feature = "local-qa")]
    test_leading_inset: Option<f32>,
    #[cfg(feature = "local-qa")]
    test_tab_actions: Option<std::sync::Arc<std::sync::Mutex<Vec<TestTabAction>>>>,
    #[cfg(feature = "local-qa")]
    test_drag_armed: bool,
    _subscriptions: Vec<Subscription>,
}

/// The options of a window whose title bar is ours.
pub fn window_options() -> WindowOptions {
    WindowOptions {
        titlebar: Some(TitlebarOptions {
            title: Some(crate::NAME.into()),
            appears_transparent: true,
            traffic_light_position: Some(point(px(16.), px(HEIGHT / 2. - 7.))),
        }),
        ..TitleBar::window_options()
    }
}

impl Shell {
    pub fn new(
        tabs: Entity<AccountTabs>,
        login: Option<Login>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut subscriptions = vec![
            cx.observe_in(&tabs, window, |this, _, window, cx| {
                this.follow_sign_out(window, cx);
                cx.notify()
            }),
            cx.subscribe_in(&tabs, window, |this, _, event, window, cx| match event {
                AccountsEvent::Show(tab) => this.show(tab.clone(), window, cx),
                AccountsEvent::IdentityMismatch => {
                    window.push_notification(t("accountTabs.identityMismatch"), cx)
                }
                AccountsEvent::Clicked => this.open_clicked(window, cx),
                AccountsEvent::Settings(tab) => this.then(tab.clone(), Next::Settings, window, cx),
                AccountsEvent::CloseFailed(tab) => {
                    this.reopen_after_failed_close(tab.clone(), window, cx)
                }
            }),
            cx.observe_window_activation(window, |this, window, cx| {
                let focused = window.is_window_active();
                this.tabs.read(cx).accounts().set_focused(focused);
                #[cfg(windows)]
                if focused {
                    this.tabs
                        .update(cx, |tabs, cx| tabs.refresh_permission(false, cx));
                }
            }),
        ];
        if let Some(updates) = updates::center(cx) {
            subscriptions.push(cx.subscribe_in(&updates, window, Self::offer_update));
        }
        if let Some(center) = assistants::center(cx) {
            subscriptions.push(cx.observe_in(&center, window, |this, _, window, cx| {
                this.follow_assistants(window, cx)
            }));
        }
        tabs.read(cx)
            .accounts()
            .set_focused(window.is_window_active());
        let first = tabs.read(cx).to_show();
        let mut this = Self {
            tabs,
            shown: None,
            login,
            next: None,
            #[cfg(feature = "local-qa")]
            test_leading_inset: None,
            #[cfg(feature = "local-qa")]
            test_tab_actions: None,
            #[cfg(feature = "local-qa")]
            test_drag_armed: false,
            _subscriptions: subscriptions,
        };
        if let Some(tab) = first {
            this.show(tab, window, cx);
        }
        this.open_clicked(window, cx);
        // The window it would stand in is still being made.
        cx.defer_in(window, Self::follow_assistants);
        this
    }

    /// Asks what an assistant wants to know, over whatever is on screen: it
    /// waits, and gives up after a while.
    fn follow_assistants(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(center) = assistants::center(cx) else {
            return;
        };
        let request = center.read(cx).current();
        let asking = assistants::asking(cx);
        if asking.map(|asking| asking.request) == request {
            return;
        }
        if let Some(asking) = asking {
            window.close_dialog_by_id(asking.dialog, cx);
            assistants::set_asking(None, cx);
        }
        let Some(request) = request else { return };
        let Some(approval) = assistants::Approval::open(request, center, cx) else {
            return;
        };
        // Other dialogs are closed from many places, and this one with them.
        // Without an answer it is asked again.
        let id = approval.entity_id();
        let released = move |this: &mut Self,
                             _: &mut assistants::Approval,
                             window: &mut Window,
                             cx: &mut Context<Self>| {
            if assistants::asking(cx).is_some_and(|asking| asking.approval == id) {
                assistants::set_asking(None, cx);
                this.follow_assistants(window, cx);
            }
        };
        cx.observe_release_in(&approval, window, released).detach();
        let dialog = window.open_dialog(cx, move |dialog, _, cx| {
            let closed = approval.clone();
            dialog
                .title(approval.read(cx).title())
                .w(px(480.))
                // A press beside it is meant for something else.
                .overlay_closable(false)
                .on_ok(|_, _, _| false)
                .on_close(move |_, _, cx| {
                    closed.update(cx, |approval, cx| approval.dismiss(cx));
                })
                .child(approval.clone())
        });
        let asking = assistants::Asking {
            request,
            dialog,
            approval: id,
        };
        assistants::set_asking(Some(asking), cx);
    }

    /// Nothing the user is in the middle of is covered: the next check offers
    /// it again, and the menu shows it at any time.
    fn offer_update(
        &mut self,
        _: &Entity<updates::UpdateCenter>,
        _: &updates::Offered,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(shown) = &self.shown
            && !window.has_active_dialog(cx)
        {
            updates::open(shown.store.clone(), window, cx);
        }
    }

    fn open_clicked(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(banner) = self.tabs.update(cx, |tabs, _| tabs.take_clicked()) {
            self.then(banner.tab.clone(), Next::Open(banner), window, cx);
        }
    }

    /// Whether the close button leaves the app in the tray, where there is one.
    pub fn close_to_tray(&self, cx: &App) -> bool {
        self.shown.as_ref().is_some_and(|shown| {
            let state = shown.store.read(cx).state();
            state.settings.values.window.close_to_tray
        })
    }

    fn show(&mut self, tab: AccountTabId, window: &mut Window, cx: &mut Context<Self>) {
        // The first account is shown while the window is still being made.
        if self.shown.is_some() {
            window.close_all_dialogs(cx);
            // The question of an assistant is about no account in particular.
            assistants::set_asking(None, cx);
            cx.defer_in(window, Self::follow_assistants);
        }
        // The old views go first: they give back their drafts and pictures.
        self.shown = None;
        avatar::reset(cx);
        let summary = self.tabs.read(cx).tab(tab.as_str()).cloned();
        // `--login` is for the first tab only, not for an account added later.
        let given = self.login.take();
        let login = summary.as_ref().and_then(sign_in_again).or_else(|| {
            // A tab without an account is a place to sign in.
            let empty = summary.is_none_or(|tab| tab.account_key.is_none());
            empty.then_some(given).flatten()
        });
        let (bridge, rx) = self.tabs.read(cx).accounts().open();
        let store = cx.new(|cx| Store::new(bridge, rx, cx));
        self.mount(tab, store, login, window, cx);
    }

    #[cfg(feature = "local-qa")]
    pub fn set_leading_inset(&mut self, inset: f32) {
        self.test_leading_inset = Some(inset);
    }

    #[cfg(feature = "local-qa")]
    pub fn set_tab_action_recorder(
        &mut self,
        recorder: std::sync::Arc<std::sync::Mutex<Vec<TestTabAction>>>,
    ) {
        self.test_tab_actions = Some(recorder);
    }

    #[cfg(feature = "local-qa")]
    pub fn mount_store(
        &mut self,
        tab: AccountTabId,
        store: Entity<Store>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.mount(tab, store, None, window, cx);
    }

    fn close_tab(&self, tab: AccountTabId, cx: &App) {
        #[cfg(feature = "local-qa")]
        if let Some(recorder) = &self.test_tab_actions {
            recorder
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .push(TestTabAction::Close(tab.clone()));
        }
        self.tabs.read(cx).accounts().close(tab);
    }

    fn mount(
        &mut self,
        tab: AccountTabId,
        store: Entity<Store>,
        login: Option<Login>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let app = cx.new(|cx| KoushiApp::new(store.clone(), login, window, cx));
        let observe_store = cx.observe(&store, |_, _, cx| cx.notify());
        let store_events = cx.subscribe_in(&store, window, Self::on_store_event);
        self.shown = Some(Shown {
            signed_out: signed_out(self.tabs.read(cx).tab(tab.as_str())),
            tab,
            store,
            app,
            remove_after_logout: None,
            _observe_store: observe_store,
            _store_events: store_events,
        });
        self.run_next(window, cx);
        cx.notify();
    }

    fn on_store_event(
        &mut self,
        store: &Entity<Store>,
        event: &StoreEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(shown) = &mut self.shown else {
            return;
        };
        if shown.store != *store {
            return;
        }
        let Some(RemoveAfterLogout::InFlight {
            request_id: pending,
            saw_signed_out,
        }) = shown.remove_after_logout
        else {
            return;
        };
        match event {
            StoreEvent::Core(CoreEvent::Account(AccountEvent::LoggedOut {
                request_id, ..
            })) if *request_id == pending => {
                let tab = shown.tab.clone();
                if saw_signed_out || signed_out(self.tabs.read(cx).tab(tab.as_str())) {
                    shown.remove_after_logout = Some(RemoveAfterLogout::Closing);
                    self.close_tab(tab, cx);
                } else {
                    shown.remove_after_logout = Some(RemoveAfterLogout::Confirmed);
                }
            }
            StoreEvent::Core(CoreEvent::Account(AccountEvent::LoggedOut { .. }))
            | StoreEvent::Lagged => {
                let tab = shown.tab.clone();
                shown.remove_after_logout = None;
                if saw_signed_out {
                    self.show(tab, window, cx);
                }
            }
            StoreEvent::Failed { request_id, .. } if *request_id == pending => {
                let tab = shown.tab.clone();
                shown.remove_after_logout = None;
                if saw_signed_out {
                    self.show(tab, window, cx);
                }
            }
            _ => {}
        }
    }

    /// An account that was just signed out gets a form that names it, or is
    /// removed if the user's confirmed "Sign out and remove" request succeeded.
    fn follow_sign_out(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(shown) = &mut self.shown else { return };
        let tab = shown.tab.clone();
        let tab_status = self.tabs.read(cx).tab(tab.as_str()).map(|t| t.status);
        if tab_status.is_none() {
            shown.remove_after_logout = None;
            return;
        }
        let is_signed_out = tab_status == Some(Status::SignedOut);
        let was_signed_out = std::mem::replace(&mut shown.signed_out, is_signed_out);
        match shown.remove_after_logout {
            Some(RemoveAfterLogout::Confirmed) if is_signed_out => {
                shown.remove_after_logout = Some(RemoveAfterLogout::Closing);
                self.close_tab(tab, cx);
                return;
            }
            Some(RemoveAfterLogout::InFlight { request_id, .. }) if is_signed_out => {
                shown.remove_after_logout = Some(RemoveAfterLogout::InFlight {
                    request_id,
                    saw_signed_out: true,
                });
                return;
            }
            Some(RemoveAfterLogout::Closing) if is_signed_out => {
                return;
            }
            Some(RemoveAfterLogout::Closing) => {
                shown.remove_after_logout = None;
            }
            _ => {}
        }
        if was_signed_out != is_signed_out && is_signed_out {
            self.show(tab, window, cx);
        }
    }

    /// The tab could not be removed after its confirmed sign-out: let it
    /// sign in again like a plain sign-out.
    fn reopen_after_failed_close(
        &mut self,
        tab: AccountTabId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(shown) = &mut self.shown else { return };
        if shown.tab != tab
            || !matches!(shown.remove_after_logout, Some(RemoveAfterLogout::Closing))
        {
            return;
        }
        shown.remove_after_logout = None;
        self.show(tab, window, cx);
    }

    /// Shows `tab` and does `next` there.
    fn then(&mut self, tab: AccountTabId, next: Next, window: &mut Window, cx: &mut Context<Self>) {
        self.next = Some((tab.clone(), next));
        if self.shown.as_ref().is_some_and(|shown| shown.tab == tab) {
            self.run_next(window, cx);
        } else {
            self.tabs.read(cx).accounts().select(tab);
        }
    }

    fn run_next(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(shown), Some((tab, next))) = (&self.shown, self.next.take()) else {
            return;
        };
        if shown.tab != tab {
            return;
        }
        let store = shown.store.clone();
        match next {
            Next::Open(banner) => {
                let target = banner.payload.target;
                shown
                    .app
                    .update(cx, |app, cx| app.open_notified(target, window, cx));
            }
            Next::Settings => {
                settings::SettingsDialog::open(store, window, cx);
            }
            Next::SignOut => {
                settings::confirm_sign_out_with_options(
                    store,
                    Some(tab.as_str().to_owned()),
                    false,
                    None,
                    window,
                    cx,
                );
            }
            Next::SignOutAndRemove => {
                let weak = cx.weak_entity();
                let tab_id = tab.clone();
                let expected_store = store.clone();
                let on_confirm =
                    std::rc::Rc::new(move |request_id: RequestId, _: &mut Window, cx: &mut App| {
                        weak.update(cx, |this, _| {
                            if let Some(shown) = &mut this.shown
                                && shown.tab == tab_id
                                && shown.store == expected_store
                            {
                                shown.remove_after_logout = Some(RemoveAfterLogout::InFlight {
                                    request_id,
                                    saw_signed_out: false,
                                });
                            }
                        })
                        .ok();
                    });
                settings::confirm_sign_out_with_options(
                    store,
                    Some(tab.as_str().to_owned()),
                    true,
                    Some(on_confirm),
                    window,
                    cx,
                );
            }
        }
    }

    fn select_tab(&self, tab: AccountTabId, cx: &App) {
        #[cfg(feature = "local-qa")]
        if let Some(recorder) = &self.test_tab_actions {
            recorder
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .push(TestTabAction::Select(tab.clone()));
        }
        self.tabs.read(cx).accounts().select(tab);
    }

    fn leading_inset(&self) -> (f32, bool) {
        #[cfg(feature = "local-qa")]
        if let Some(inset) = self.test_leading_inset {
            return (inset, true);
        }
        if cfg!(target_os = "macos") {
            (MACOS_LEADING_INSET, true)
        } else {
            (DEFAULT_LEADING_INSET, false)
        }
    }

    fn strip(
        &self,
        row1_tabs: &[AccountTabSummary],
        selected: &str,
        closable: bool,
        layout: TitleBarLayout,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let tabs: Vec<_> = row1_tabs
            .iter()
            .map(|tab| self.tab(tab, tab.id == selected, closable, layout.tab_width, cx))
            .collect();
        h_flex()
            .flex_1()
            .min_w_0()
            .items_center()
            .gap(px(TAB_GAP))
            .when(!tabs.is_empty(), |this| {
                this.child(
                    h_flex()
                        .id("account-tabs")
                        .test_support()
                        .role(Role::TabList)
                        .aria_label(t("settings.accountSettings"))
                        .flex_none()
                        .items_center()
                        .gap(px(TAB_GAP))
                        .children(tabs),
                )
            })
            .child(
                Button::new("add-account")
                    .ghost()
                    .flex_none()
                    .size(px(ADD_ACCOUNT_WIDTH))
                    .border_1()
                    .border_color(cx.theme().border)
                    .icon(IconName::Plus)
                    .tooltip(t("accountTabs.addAccount"))
                    .on_click(cx.listener(|this, _, _, cx| {
                        #[cfg(feature = "local-qa")]
                        if let Some(recorder) = &this.test_tab_actions {
                            recorder
                                .lock()
                                .unwrap_or_else(|e| e.into_inner())
                                .push(TestTabAction::Add);
                        }
                        this.tabs.read(cx).accounts().add();
                    })),
            )
    }

    fn overflow_row(
        &self,
        row2_tabs: &[AccountTabSummary],
        overflow_tabs: Vec<AccountTabSummary>,
        selected: &str,
        closable: bool,
        leading_inset: f32,
        frame_width: f32,
        scale: f32,
        layout: TitleBarLayout,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if !layout.has_second_row() {
            return None;
        }
        let tabs: Vec<_> = row2_tabs
            .iter()
            .map(|tab| self.tab(tab, tab.id == selected, closable, layout.tab_width, cx))
            .collect();
        let more_menu = (!overflow_tabs.is_empty()).then(|| {
            let max_menu_width = (frame_width - 16.).max(160.).min(340. * scale);
            self.more_accounts_menu(
                overflow_tabs,
                layout.more_menu_width,
                max_menu_width,
                scale,
                cx,
            )
        });
        Some(
            h_flex()
                .id("account-tabs-overflow-row")
                .test_support()
                .flex_none()
                .w_full()
                .min_w_0()
                .h(px(OVERFLOW_ROW_HEIGHT))
                .pl(px(leading_inset))
                .pr(px(RIGHT_PADDING))
                .items_center()
                .gap(px(layout.row2_gap))
                .bg(cx.theme().title_bar)
                .border_b_1()
                .border_color(cx.theme().title_bar_border)
                .when(!tabs.is_empty(), |this| {
                    this.child(
                        h_flex()
                            .id("account-tabs-row-2")
                            .test_support()
                            .role(Role::TabList)
                            .aria_label(t("settings.accountSettings"))
                            .flex_none()
                            .items_center()
                            .gap(px(TAB_GAP))
                            .children(tabs),
                    )
                })
                .children(more_menu)
                .into_any_element(),
        )
    }

    fn more_accounts_menu(
        &self,
        overflow: Vec<AccountTabSummary>,
        more_menu_width: f32,
        max_menu_width: f32,
        scale: f32,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let count = overflow.len().to_string();
        let more_label = tf("accountTabs.moreAccounts", &[("count", &count)]);
        let menu_label = more_label.clone();
        let weak = cx.entity().downgrade();
        let min_menu_w = (220. * scale).min(max_menu_width);
        Button::new("more-accounts")
            .outline()
            .small()
            .flex_none()
            .h(px(32.))
            .w(px(more_menu_width))
            .label(more_label.clone())
            .dropdown_caret(true)
            .accessibility_label(more_label.clone())
            .tooltip(more_label)
            .dropdown_menu_with_anchor(Anchor::TopRight, move |menu, _, _| {
                let mut menu = menu
                    .accessibility_label(menu_label.clone())
                    .min_w(px(min_menu_w))
                    .max_w(px(max_menu_width));
                for tab in &overflow {
                    let tab_for_render = tab.clone();
                    let accessible = tab_accessible_label(tab);
                    let select_id = AccountTabId::from_string(tab.id.clone());
                    let weak = weak.clone();
                    menu = menu.item(
                        PopupMenuItem::element(move |_, cx| {
                            overflow_account_item(&tab_for_render, cx)
                        })
                        .accessibility_label(accessible)
                        .on_click(move |_, _, cx| {
                            let _ = weak.update(cx, |this, cx| {
                                this.select_tab(select_id.clone(), cx);
                            });
                        }),
                    );
                }
                menu
            })
            .into_any_element()
    }

    fn tab(
        &self,
        tab: &AccountTabSummary,
        selected: bool,
        closable: bool,
        tab_width: f32,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let label = tab_label(tab);
        let server = tab.homeserver.as_deref().map(server_name);
        let title: SharedString = match server {
            Some(server) => format!("{label} · {server}").into(),
            None => label.clone(),
        };
        let id = AccountTabId::from_string(tab.id.clone());
        let removable =
            tab.status == Status::SignedOut || (tab.status == Status::AddAccount && closable);
        let picture = avatar::known(
            tab.avatar_source_ref.as_deref(),
            &label,
            tab.account_key.as_deref().unwrap_or(&tab.id),
            22.,
            cx,
        );
        let signals = signals(tab, cx);
        let accessible = tab_accessible_label(tab);
        let theme = cx.theme();
        let weak = cx.entity().downgrade();
        let signed_in = tab.account_key.is_some()
            && matches!(
                tab.status,
                Status::Ready | Status::NeedsVerification | Status::Error
            );
        let has_settings = matches!(tab.status, Status::Ready | Status::NeedsVerification);
        let (select, close) = (id.clone(), id.clone());
        let body = h_flex()
            .id(SharedString::from(format!("account-tab-{}", tab.id)))
            .test_support()
            .role(Role::Tab)
            .aria_selected(selected)
            .aria_label(accessible)
            .h(px(32.))
            .w(px(tab_width))
            .flex_none()
            .min_w_0()
            .overflow_hidden()
            .px(px(9.))
            .gap(px(6.))
            .items_center()
            .rounded(px(8.))
            .border_1()
            .border_color(transparent_black())
            .text_color(theme.muted_foreground)
            .cursor_pointer()
            .map(|this| {
                if selected {
                    this.border_color(theme.border)
                        .bg(theme.background)
                        .text_color(theme.foreground)
                } else {
                    this.hover(|style| style.bg(theme.list_hover))
                }
            })
            .map(|this| {
                crate::ui::tooltip_beside_menu(
                    this,
                    SharedString::from(format!("tab-{}", tab.id)),
                    move |window, cx| Tooltip::new(title.clone()).build(window, cx),
                    cx,
                )
            })
            // The press belongs to the tab, not to moving the window.
            .on_mouse_down(MouseButton::Left, |_, window, _| window.prevent_default())
            .on_click(cx.listener(move |this, _, _, cx| {
                this.select_tab(select.clone(), cx);
            }))
            .child(picture)
            .child(
                h_flex()
                    .flex_1()
                    .min_w_0()
                    .items_center()
                    .gap(px(5.))
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .text_size(px(12.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(label.clone()),
                    )
                    .children(server.map(|server| {
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_size(px(11.))
                            .text_color(rgb(theme::tokens(cx).faint))
                            .child(server.to_owned())
                    })),
            )
            .children(signals)
            .when(removable, |this| {
                let text = if tab.status == Status::AddAccount {
                    t("accountTabs.cancelAddAccount")
                } else {
                    tf("accountTabs.removeFromList", &[("account", &label)])
                };
                this.child(
                    Button::new(SharedString::from(format!("close-account-tab-{}", tab.id)))
                        .ghost()
                        .xsmall()
                        .flex_none()
                        .icon(IconName::Close)
                        .tooltip(text)
                        .on_click(cx.listener(move |this, _, _, cx| {
                            cx.stop_propagation();
                            this.close_tab(close.clone(), cx);
                        })),
                )
            });
        if !signed_in {
            return body.into_any_element();
        }
        body.context_menu(move |menu, _, _| {
            let entry = |text: &str, next: fn() -> Next| {
                let (weak, id) = (weak.clone(), id.clone());
                PopupMenuItem::new(t(text)).on_click(move |_, window, cx| {
                    weak.update(cx, |this, cx| this.then(id.clone(), next(), window, cx))
                        .ok();
                })
            };
            menu.when(has_settings, |menu| {
                menu.item(entry("accountTabs.menuAccountSettings", || Next::Settings))
                    .separator()
            })
            .item(entry("accountTabs.menuSignOut", || Next::SignOut))
            .item(entry("accountTabs.menuSignOutAndRemove", || {
                Next::SignOutAndRemove
            }))
        })
        .into_any_element()
    }
}

fn tab_status_label(status: Status) -> SharedString {
    t(match status {
        Status::AddAccount => "accountTabs.addAccount",
        Status::Restoring => "accountTabs.restoring",
        Status::Authenticating => "accountTabs.authenticating",
        Status::NeedsVerification => "accountTabs.needsVerification",
        Status::Ready => "accountTabs.ready",
        Status::SignedOut => "accountTabs.signedOut",
        Status::LoggingOut => "accountTabs.loggingOut",
        Status::Error => "accountTabs.error",
    })
}

fn account_identity(tab: &AccountTabSummary, label: &str) -> Option<String> {
    tab.account_key
        .as_deref()
        .filter(|key| *key != label)
        .map(str::to_owned)
        .or_else(|| {
            tab.homeserver
                .as_deref()
                .map(|hs| server_name(hs).to_owned())
                .filter(|hs| hs != label)
        })
}

fn tab_accessible_label(tab: &AccountTabSummary) -> SharedString {
    let label = tab_label(tab);
    let account: SharedString = match account_identity(tab, label.as_ref()) {
        Some(identity) => format!("{label} ({identity})").into(),
        None => label,
    };
    let status = tab_status_label(tab.status);
    let mut text = tf(
        "accountTabs.select",
        &[("account", &account), ("status", &status)],
    )
    .to_string();
    if tab.shows_counts && tab.unread_count > 0 {
        text.push_str(&format!(", {}", tab.unread_count));
    }
    if tab.shows_counts && tab.invite_count > 0 {
        let invites = tf(
            "accountTabs.inviteCount",
            &[("count", &tab.invite_count.to_string())],
        );
        text.push_str(&format!(", {invites}"));
    }
    text.into()
}

fn overflow_account_item(tab: &AccountTabSummary, cx: &mut App) -> AnyElement {
    let label = tab_label(tab);
    let identity = account_identity(tab, label.as_ref());
    let picture = avatar::known(
        tab.avatar_source_ref.as_deref(),
        &label,
        tab.account_key.as_deref().unwrap_or(&tab.id),
        20.,
        cx,
    );
    let signals = signals(tab, cx);
    h_flex()
        .id(SharedString::from(format!("more-account-item-{}", tab.id)))
        .test_support()
        .w_full()
        .min_w_0()
        .items_center()
        .gap(px(8.))
        .py(px(2.))
        .child(picture)
        .child(
            v_flex()
                .flex_1()
                .min_w_0()
                .child(
                    div()
                        .min_w_0()
                        .truncate()
                        .text_size(px(12.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(label),
                )
                .children(identity.map(|id| {
                    div()
                        .min_w_0()
                        .truncate()
                        .text_size(px(11.))
                        .text_color(rgb(theme::tokens(cx).faint))
                        .child(id)
                })),
        )
        .children(signals)
        .into_any_element()
}

/// The signals at the end of a tab: counts, or what the account is waiting for.
fn signals(tab: &AccountTabSummary, cx: &App) -> Vec<AnyElement> {
    let tokens = theme::tokens(cx);
    let dot = |colour: u32| {
        div()
            .size(px(8.))
            .flex_none()
            .rounded_full()
            .bg(rgb(colour))
            .into_any_element()
    };
    match tab.status {
        Status::Ready => {
            let (unread, invites) = if tab.shows_counts {
                (tab.unread_count, tab.invite_count)
            } else {
                (0, 0)
            };
            let mut signals = Vec::new();
            if unread > 0 {
                signals.push(crate::ui::badge(unread, tokens.mention).into_any_element());
            }
            if invites > 0 {
                let label = tf(
                    "accountTabs.inviteCount",
                    &[("count", &invites.to_string())],
                );
                signals.push(
                    crate::ui::badge(invites, tokens.success)
                        .id(SharedString::from(format!("account-tab-invite-{}", tab.id)))
                        .test_support()
                        .aria_label(label.clone())
                        .test_text(label.clone())
                        .tooltip(move |window, cx| Tooltip::new(label.clone()).build(window, cx))
                        .into_any_element(),
                );
            }
            if signals.is_empty() {
                signals.push(dot(tokens.success));
            }
            signals
        }
        Status::NeedsVerification => vec![
            Icon::new(IconName::TriangleAlert)
                .with_size(Size::Small)
                .text_color(cx.theme().warning)
                .into_any_element(),
        ],
        Status::Restoring | Status::Authenticating | Status::LoggingOut => {
            vec![Spinner::new().with_size(Size::XSmall).into_any_element()]
        }
        Status::Error => vec![dot(tokens.mention)],
        Status::SignedOut => vec![dot(tokens.faint)],
        Status::AddAccount => Vec::new(),
    }
}

/// The form of an account that signed out here: only its password is missing.
fn signed_out(tab: Option<&AccountTabSummary>) -> bool {
    tab.is_some_and(|tab| tab.status == Status::SignedOut)
}

fn sign_in_again(tab: &AccountTabSummary) -> Option<Login> {
    if tab.status != Status::SignedOut {
        return None;
    }
    Some(Login {
        homeserver: tab.homeserver.clone()?,
        username: tab.account_key.clone()?,
        ..Login::default()
    })
}

impl Shell {
    fn notification_notice(&self, cx: &Context<Self>) -> Option<Div> {
        let state = self.shown.as_ref()?.store.read(cx).state();
        if !matches!(
            state.session,
            koushi_gpui_bridge::state::SessionState::Ready(_)
        ) {
            return None;
        }
        let n = &state.settings.values.notifications;
        let missing =
            self.tabs
                .read(cx)
                .missing_notifications([n.desktop_notifications, n.sound, n.badges]);
        if !missing.contains(&true) {
            return None;
        }
        let tabs = self.tabs.clone();
        let dismiss = move |permanently, cx: &mut App| {
            tabs.update(cx, |tabs, cx| {
                tabs.dismiss_notification_notice(permanently, cx)
            });
        };
        let not_now = dismiss.clone();
        Some(
            v_flex()
                .px_4()
                .py_2()
                .gap_2()
                .bg(cx.theme().muted)
                .children(
                    CONSEQUENCES
                        .into_iter()
                        .zip(missing)
                        .filter(|(_, blocked)| *blocked)
                        .map(|(key, _)| {
                            use gpui_kit::base::TestTextExt as _;
                            let text = t(key);
                            div().text_sm().child(text.clone()).test_text(text)
                        }),
                )
                .child(
                    h_flex()
                        .gap_2()
                        .flex_wrap()
                        .child(
                            Button::new("notification-notice-settings")
                                .small()
                                .outline()
                                .label(t("settings.notificationOsPermissionOpenSettings"))
                                .on_click(|_, _, _| notifications::open_system_settings()),
                        )
                        .child(
                            Button::new("notification-notice-later")
                                .small()
                                .label(t("settings.notificationOsNotNow"))
                                .on_click(move |_, _, cx| not_now(None, cx)),
                        )
                        .child(
                            Button::new("notification-notice-never")
                                .small()
                                .label(t("settings.notificationOsDontRemind"))
                                .on_click(move |_, _, cx| dismiss(Some(missing), cx)),
                        ),
                ),
        )
    }
}

#[cfg(test)]
#[path = "notification_notice_tests.rs"]
mod notification_notice_tests;

impl Render for Shell {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        crate::ui::refresh_placeholders(window, cx);
        let (leading_inset, custom_leading) = self.leading_inset();
        let rem = f32::from(window.rem_size());
        let scale = rem / 16.;
        let fullscreen_inset = if window.is_fullscreen() && !custom_leading {
            0.75 * rem
        } else {
            0.
        };
        let frame_width = (f32::from(window.viewport_size().width)
            - client_frame_horizontal_inset(window))
        .max(0.);
        let bar_width =
            (frame_width - leading_inset - fullscreen_inset - window_controls_width(window, cx))
                .max(0.);
        let available_width = (bar_width - RIGHT_PADDING).max(0.);
        let row2_available_width = (frame_width - leading_inset - RIGHT_PADDING).max(0.);

        let snapshot = self.tabs.read(cx).tabs().clone();
        let closable = snapshot.tabs.len() > 1;
        let (visible, selected_idx) =
            visible_tabs_and_selected(&snapshot.tabs, &snapshot.selected_tab_id);
        // Budget only the trailing controls actually rendered on row 1.
        // Exception to fixed-width selection stability: switching between a
        // signed-in account (`Full`) and a signed-out/unusable account
        // (`DiagnosticsOnly`) changes this budget and can collapse/expand the
        // second row when the remaining tabs fit/overflow row 1.
        let tools_mode = match &self.shown {
            None => TitleToolsMode::None,
            Some(shown) if shown.app.read(cx).has_full_title_tools(cx) => TitleToolsMode::Full,
            Some(_) => TitleToolsMode::DiagnosticsOnly,
        };
        let layout = TitleBarLayout::compute_for_tools(
            available_width,
            row2_available_width,
            scale,
            visible.len(),
            tools_mode,
        );
        let partition = partition_tabs(
            visible.len(),
            selected_idx,
            layout.row1_count,
            layout.row2_count,
        );
        let row1_tabs: Vec<AccountTabSummary> = partition
            .row1
            .iter()
            .map(|&ix| visible[ix].clone())
            .collect();
        let row2_tabs: Vec<AccountTabSummary> = partition
            .row2
            .iter()
            .map(|&ix| visible[ix].clone())
            .collect();
        let overflow_tabs: Vec<AccountTabSummary> = partition
            .overflow
            .iter()
            .map(|&ix| visible[ix].clone())
            .collect();

        let tools = self
            .shown
            .as_ref()
            .and_then(|shown| shown.app.update(cx, |app, cx| app.title_tools(layout, cx)));
        let overflow_row = self.overflow_row(
            &row2_tabs,
            overflow_tabs,
            &snapshot.selected_tab_id,
            closable,
            leading_inset,
            frame_width,
            scale,
            layout,
            cx,
        );
        let title_row = h_flex()
            .id("title-bar-row")
            .test_support()
            .w(px(bar_width))
            .h_full()
            .min_w_0()
            .pr(px(RIGHT_PADDING))
            .gap(px(layout.row_gap))
            .child(self.strip(&row1_tabs, &snapshot.selected_tab_id, closable, layout, cx))
            .children(tools);
        #[cfg(feature = "local-qa")]
        let title_row = title_row
            .on_mouse_down_out(cx.listener(|this, _, _, _| {
                this.test_drag_armed = false;
            }))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, window, _| {
                    this.test_drag_armed = !window.default_prevented();
                }),
            )
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, _, _, _| {
                    this.test_drag_armed = false;
                }),
            )
            .on_mouse_move(cx.listener(|this, event: &MouseMoveEvent, _, _| {
                if event.pressed_button != Some(MouseButton::Left) {
                    this.test_drag_armed = false;
                    return;
                }
                if this.test_drag_armed {
                    this.test_drag_armed = false;
                    if let Some(recorder) = &this.test_tab_actions {
                        recorder
                            .lock()
                            .unwrap_or_else(|e| e.into_inner())
                            .push(TestTabAction::WindowDragMove);
                    }
                }
            }));
        v_flex()
            .size_full()
            .bg(cx.theme().background)
            .child(
                TitleBar::new()
                    .w_full()
                    .min_w_0()
                    .h(px(HEIGHT))
                    .bg(cx.theme().title_bar)
                    .when(layout.has_second_row(), |this| this.border_b_0())
                    .when(custom_leading, |this| this.pl(px(leading_inset)))
                    .child(title_row),
            )
            .children(overflow_row)
            .children(self.notification_notice(cx))
            .child(
                div()
                    .id("shell-content")
                    .test_support()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .map(|this| match &self.shown {
                        Some(shown) => this.child(shown.app.clone()),
                        None => this
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(Spinner::new()),
                    }),
            )
    }
}

#[cfg(test)]
mod title_bar_layout_tests {
    use koushi_gpui_bridge::accounts::{AccountTabStatus, AccountTabSummary};

    use super::{
        ADD_ACCOUNT_WIDTH, COMPACT_TAB_MAX_WIDTH, DEFAULT_LEADING_INSET, MACOS_LEADING_INSET,
        RIGHT_PADDING, TAB_GAP, TitleBarLayout, TitleToolsMode, partition_tabs,
        strip_width_for_tabs, tab_accessible_label, visible_tabs_and_selected,
    };

    fn synthetic_summary(id: &str, hidden: bool) -> AccountTabSummary {
        AccountTabSummary {
            id: id.to_owned(),
            account_key: Some(format!("@{id}:example.invalid")),
            homeserver: Some("https://example.invalid".into()),
            display_name: Some(format!("Account {id}")),
            device_id: Some("DEVICE".into()),
            device_display_name: None,
            avatar_mxc_uri: None,
            avatar_source_ref: None,
            status: AccountTabStatus::Ready,
            unread_count: 0,
            invite_count: 0,
            shows_counts: true,
            hidden,
        }
    }

    fn assert_layout_fits(
        label: &str,
        row1_available: f32,
        row2_available: f32,
        scale: f32,
        tabs: usize,
        layout: TitleBarLayout,
    ) {
        assert_eq!(
            layout.row1_count + layout.row2_count + layout.overflow_count,
            tabs,
            "{label}: partition count mismatch: {layout:?}"
        );
        assert!(
            layout.tools_width + layout.row_gap <= row1_available + 0.5,
            "{label}: tools exceed row 1: {layout:?}"
        );
        if layout.row1_count > 0 || row1_available >= ADD_ACCOUNT_WIDTH + layout.row_gap {
            let row1_strip = strip_width_for_tabs(layout.row1_count, layout.tab_width);
            assert!(
                row1_strip + layout.row_gap + layout.tools_width <= row1_available + 0.5,
                "{label}: row 1 overflows ({row1_strip} + {} + {} > {row1_available}): {layout:?}",
                layout.row_gap,
                layout.tools_width
            );
        }
        if layout.has_second_row() {
            let mut row2_used = if layout.row2_count > 0 {
                layout.row2_count as f32 * layout.tab_width
                    + (layout.row2_count - 1) as f32 * TAB_GAP
            } else {
                0.
            };
            if layout.overflow_count > 0 {
                if layout.row2_count > 0 {
                    row2_used += layout.row2_gap;
                }
                row2_used += layout.more_menu_width;
            }
            assert!(
                row2_used <= row2_available + 0.5,
                "{label}: row 2 overflows ({row2_used} > {row2_available}): {layout:?}"
            );
        }
        if tabs > 0 && row2_available > 0. {
            assert!(
                layout.row1_count + layout.row2_count >= 1,
                "{label}: selected tab must always be visible: {layout:?}"
            );
            assert!(
                layout.tab_width > 0.,
                "{label}: visible tab must have positive width: {layout:?}"
            );
        }
        assert!(
            layout.row_count() <= 2,
            "{label}: header limited to two rows: {layout:?}"
        );
        let _ = (scale, ADD_ACCOUNT_WIDTH);
    }

    #[core::prelude::v1::test]
    fn layout_budget_reserves_strip_and_trailing_controls_across_widths_and_zoom() {
        for (label, row1_chrome, row2_chrome) in [
            (
                "macos",
                MACOS_LEADING_INSET + RIGHT_PADDING,
                MACOS_LEADING_INSET + RIGHT_PADDING,
            ),
            (
                "linux-csd",
                DEFAULT_LEADING_INSET + 102. + RIGHT_PADDING,
                DEFAULT_LEADING_INSET + RIGHT_PADDING,
            ),
            (
                "linux-csd-untiled",
                42. + DEFAULT_LEADING_INSET + 102. + RIGHT_PADDING,
                42. + DEFAULT_LEADING_INSET + RIGHT_PADDING,
            ),
            (
                "linux-ssd",
                DEFAULT_LEADING_INSET + RIGHT_PADDING,
                DEFAULT_LEADING_INSET + RIGHT_PADDING,
            ),
            (
                "windows",
                DEFAULT_LEADING_INSET + 102. + RIGHT_PADDING,
                DEFAULT_LEADING_INSET + RIGHT_PADDING,
            ),
        ] {
            for scale in [1.0_f32, 1.3, 1.5] {
                for tabs in [1_usize, 3, 5, 10] {
                    for width in [480.0_f32, 640., 800., 940., 1066., 1280.] {
                        let row1_avail = width - row1_chrome;
                        let row2_avail = width - row2_chrome;
                        let layout = TitleBarLayout::compute(row1_avail, row2_avail, scale, tabs);
                        assert_layout_fits(
                            &format!("{label} scale={scale} tabs={tabs} width={width}"),
                            row1_avail,
                            row2_avail,
                            scale,
                            tabs,
                            layout,
                        );
                        if width >= 640. {
                            assert!(
                                row1_avail - layout.tools_width - layout.row_gap >= 120.,
                                "{label} scale={scale} tabs={tabs} width={width}: strip starved: {layout:?}"
                            );
                        }
                    }
                }
            }
        }

        // Degenerate ultra-narrow viewport (`row2_available <= TAB_GAP`) still keeps
        // the selected tab visible with positive width and never overflows row 2.
        for row2_avail in [2.0_f32, 4.0, TAB_GAP, TAB_GAP + 1.0] {
            let layout = TitleBarLayout::compute(0., row2_avail, 1.5, 4);
            assert_layout_fits("degenerate-narrow", 0., row2_avail, 1.5, 4, layout);
            assert_eq!(layout.row1_count, 0);
            assert_eq!(layout.row2_count, 1);
            assert_eq!(layout.overflow_count, 3);
            assert!(layout.tab_width > 0.);
        }

        let narrow_1x = TitleBarLayout::compute(640. - 110., 640. - 110., 1.0, 3);
        assert!(narrow_1x.compact_scope);
        assert!(!narrow_1x.compact_search);
        assert_eq!(narrow_1x.row_count(), 2);

        let narrow_zoom = TitleBarLayout::compute(640. - 110., 640. - 110., 1.5, 3);
        assert!(narrow_zoom.compact_scope);
        assert!(narrow_zoom.compact_search);
        assert_eq!(narrow_zoom.row_count(), 2);

        let mid = TitleBarLayout::compute(940. - 110., 940. - 110., 1.0, 3);
        assert!(!mid.compact_scope);
        assert!(!mid.compact_search);

        let wide = TitleBarLayout::compute(1280. - 110., 1280. - 110., 1.0, 3);
        assert!(!wide.compact_scope);
        assert!(!wide.compact_search);
        assert_eq!(wide.row_count(), 1);
        assert_eq!(wide.row1_count, 3);
        assert_eq!(wide.row2_count, 0);
        assert_eq!(wide.overflow_count, 0);
    }

    #[core::prelude::v1::test]
    fn widening_is_monotonic_and_signed_out_budgets_only_rendered_controls() {
        let macos_chrome = MACOS_LEADING_INSET + RIGHT_PADDING;

        // Exhaustive monotonicity check: widening by 1px must never increase row count
        // or overflow count across scales, tab counts, tool modes, and platform insets.
        for (label, row1_chrome, row2_chrome) in [
            ("macos", macos_chrome, macos_chrome),
            (
                "linux-csd",
                DEFAULT_LEADING_INSET + 102. + RIGHT_PADDING,
                DEFAULT_LEADING_INSET + RIGHT_PADDING,
            ),
            (
                "linux-ssd",
                DEFAULT_LEADING_INSET + RIGHT_PADDING,
                DEFAULT_LEADING_INSET + RIGHT_PADDING,
            ),
        ] {
            for mode in [TitleToolsMode::Full, TitleToolsMode::DiagnosticsOnly] {
                for scale in [1.0_f32, 1.15, 1.3, 1.5] {
                    for tabs in 1..=10 {
                        let mut prev: Option<TitleBarLayout> = None;
                        for width in 360..=1500 {
                            let row1 = (width as f32 - row1_chrome).max(0.);
                            let row2 = (width as f32 - row2_chrome).max(0.);
                            let cur =
                                TitleBarLayout::compute_for_tools(row1, row2, scale, tabs, mode);
                            assert_layout_fits(
                                &format!("{label} {mode:?} scale={scale} tabs={tabs} w={width}"),
                                row1,
                                row2,
                                scale,
                                tabs,
                                cur,
                            );
                            if let Some(p) = prev {
                                assert!(
                                    cur.row_count() <= p.row_count(),
                                    "{label} {mode:?} scale={scale} tabs={tabs} w={width}: row count regressed {} -> {} ({p:?} -> {cur:?})",
                                    p.row_count(),
                                    cur.row_count()
                                );
                                assert!(
                                    cur.overflow_count <= p.overflow_count,
                                    "{label} {mode:?} scale={scale} tabs={tabs} w={width}: overflow regressed {} -> {} ({p:?} -> {cur:?})",
                                    p.overflow_count,
                                    cur.overflow_count
                                );
                            }
                            prev = Some(cur);
                        }
                    }
                }
            }
        }

        // Regression 1: 2 accounts, macOS inset, 1.15x zoom across 857 -> 858px keeps tabs
        // compact (160px) on a single row instead of wrapping to 2 rows.
        let at_857 = TitleBarLayout::compute(857. - macos_chrome, 857. - macos_chrome, 1.15, 2);
        let at_858 = TitleBarLayout::compute(858. - macos_chrome, 858. - macos_chrome, 1.15, 2);
        assert_eq!(at_857.row_count(), 1);
        assert_eq!(at_858.row_count(), 1);
        assert_eq!(at_858.tab_width, COMPACT_TAB_MAX_WIDTH);

        // Regression C: 7 accounts, macOS inset, 1.3x zoom across 954 -> 955px keeps all 7
        // accounts visible on 2 rows with 0 overflow instead of hiding 2 in More accounts.
        let at_954 = TitleBarLayout::compute(954. - macos_chrome, 954. - macos_chrome, 1.3, 7);
        let at_955 = TitleBarLayout::compute(955. - macos_chrome, 955. - macos_chrome, 1.3, 7);
        assert_eq!(at_954.overflow_count, 0);
        assert_eq!(at_955.overflow_count, 0);
        assert_eq!(at_955.row1_count + at_955.row2_count, 7);

        // Regression 2 & A: signed-out (DiagnosticsOnly) budgets only Diagnostics, so
        // 2 tabs at 640px and 3 tabs at 1066px with macOS insets fit on a single row.
        let signed_out_640 = TitleBarLayout::compute_for_tools(
            640. - macos_chrome,
            640. - macos_chrome,
            1.0,
            2,
            TitleToolsMode::DiagnosticsOnly,
        );
        assert_eq!(signed_out_640.row_count(), 1);
        assert_eq!(signed_out_640.row1_count, 2);

        let signed_out_1066 = TitleBarLayout::compute_for_tools(
            1066. - macos_chrome,
            1066. - macos_chrome,
            1.0,
            3,
            TitleToolsMode::DiagnosticsOnly,
        );
        assert_eq!(signed_out_1066.row_count(), 1);
        assert_eq!(signed_out_1066.row1_count, 3);

        // Tools-mode selection-stability exception: at 1000px macOS 1x with 3 non-hidden
        // accounts, Full tools wrap to 2 rows while DiagnosticsOnly fits on 1 row, and
        // switching back to Full wraps back to 2 rows.
        let avail_1000 = 1000. - macos_chrome;
        let full_1000 =
            TitleBarLayout::compute_for_tools(avail_1000, avail_1000, 1.0, 3, TitleToolsMode::Full);
        let diag_1000 = TitleBarLayout::compute_for_tools(
            avail_1000,
            avail_1000,
            1.0,
            3,
            TitleToolsMode::DiagnosticsOnly,
        );
        assert_eq!(full_1000.row_count(), 2);
        assert_eq!(diag_1000.row_count(), 1);
        assert_eq!(diag_1000.row1_count, 3);
        let back_full_1000 =
            TitleBarLayout::compute_for_tools(avail_1000, avail_1000, 1.0, 3, TitleToolsMode::Full);
        assert_eq!(back_full_1000, full_1000);
    }

    #[core::prelude::v1::test]
    fn single_account_stays_on_one_row_and_three_long_tabs_hit_exact_wrap_boundary() {
        let macos_chrome = MACOS_LEADING_INSET + RIGHT_PADDING;
        // Single account stays on one row across narrow and wide widths.
        for width in [480.0_f32, 640., 800., 1066., 1280.] {
            for scale in [1.0_f32, 1.5] {
                let avail = width - macos_chrome;
                let layout = TitleBarLayout::compute(avail, avail, scale, 1);
                assert_eq!(
                    layout.row_count(),
                    1,
                    "width={width} scale={scale}: {layout:?}"
                );
                assert_eq!(layout.row1_count, 1);
                assert_eq!(layout.row2_count, 0);
                assert_eq!(layout.overflow_count, 0);
            }
        }

        // Three tabs at 1066 logical px with macOS insets fit cleanly on one row at compact 160px
        // width without clipping or losing full search/scope; four tabs wrap cleanly to two rows.
        let three_at_1066 =
            TitleBarLayout::compute(1066. - macos_chrome, 1066. - macos_chrome, 1.0, 3);
        assert_eq!(three_at_1066.row_count(), 1);
        assert_eq!(three_at_1066.row1_count, 3);
        assert_eq!(three_at_1066.tab_width, COMPACT_TAB_MAX_WIDTH);
        assert!(!three_at_1066.compact_scope);
        assert!(!three_at_1066.compact_search);

        let four_at_1066 =
            TitleBarLayout::compute(1066. - macos_chrome, 1066. - macos_chrome, 1.0, 4);
        assert_eq!(four_at_1066.row_count(), 2);
        assert_eq!(four_at_1066.row1_count, 2);
        assert_eq!(four_at_1066.row2_count, 2);
        assert_eq!(four_at_1066.overflow_count, 0);

        // Find the exact just-overflowing / just-fitting boundary for 3 tabs with macOS insets.
        let mut last_two_row = None;
        let mut first_one_row = None;
        for w in 800..=1280 {
            let avail = w as f32 - macos_chrome;
            let layout = TitleBarLayout::compute(avail, avail, 1.0, 3);
            if layout.row_count() == 2 {
                last_two_row = Some((w, layout));
            } else if first_one_row.is_none() {
                first_one_row = Some((w, layout));
            }
        }
        let (just_overflow_w, just_overflow) = last_two_row.expect("must have 2-row width");
        let (just_fit_w, just_fit) = first_one_row.expect("must collapse to 1 row");
        assert_eq!(just_fit_w, just_overflow_w + 1);
        assert_eq!(just_overflow_w, 1000);
        assert_eq!(just_fit_w, 1001);
        assert_eq!(just_overflow.row1_count, 2);
        assert_eq!(just_overflow.row2_count, 1);
        assert_eq!(just_overflow.overflow_count, 0);
        assert_eq!(just_fit.row1_count, 3);
        assert_eq!(just_fit.row2_count, 0);
        assert_eq!(just_fit.overflow_count, 0);
    }

    #[core::prelude::v1::test]
    fn strip_partition_exchanges_selected_overflow_account_and_respects_hidden_rules() {
        let tabs = vec![
            synthetic_summary("a", false),
            synthetic_summary("b", false),
            synthetic_summary("c", true),
            synthetic_summary("d", false),
            synthetic_summary("e", false),
            synthetic_summary("f", false),
            synthetic_summary("g", false),
        ];

        // Hidden tab `c` is excluded when not selected.
        let (visible, sel) = visible_tabs_and_selected(&tabs, "a");
        let ids: Vec<&str> = visible.iter().map(|t| t.id.as_str()).collect();
        assert_eq!(ids, vec!["a", "b", "d", "e", "f", "g"]);
        assert_eq!(sel, Some(0));

        // 2 on row 1, 2 on row 2 -> 2 in overflow menu.
        let part = partition_tabs(visible.len(), sel, 2, 2);
        assert_eq!(part.row1, vec![0, 1]);
        assert_eq!(part.row2, vec![2, 3]);
        assert_eq!(part.overflow, vec![4, 5]);

        // Selecting the last account (`g`, index 5) exchanges it with the last visible tab (`e`, index 3)
        // while keeping the remaining overflow accounts in their underlying order (`e`, `f`).
        let (visible_g, sel_g) = visible_tabs_and_selected(&tabs, "g");
        assert_eq!(sel_g, Some(5));
        let part_g = partition_tabs(visible_g.len(), sel_g, 2, 2);
        assert_eq!(part_g.row1, vec![0, 1]);
        assert_eq!(part_g.row2, vec![2, 5]);
        assert_eq!(part_g.overflow, vec![3, 4]);
        let row2_ids: Vec<&str> = part_g
            .row2
            .iter()
            .map(|&ix| visible_g[ix].id.as_str())
            .collect();
        let overflow_ids: Vec<&str> = part_g
            .overflow
            .iter()
            .map(|&ix| visible_g[ix].id.as_str())
            .collect();
        assert_eq!(row2_ids, vec!["d", "g"]);
        assert_eq!(overflow_ids, vec!["e", "f"]);

        // Hidden tab `c` becomes visible when selected and is guaranteed a complete visible tab.
        let (visible_c, sel_c) = visible_tabs_and_selected(&tabs, "c");
        assert_eq!(visible_c.len(), 7);
        assert_eq!(sel_c, Some(2));
        let part_c = partition_tabs(visible_c.len(), sel_c, 1, 1);
        assert_eq!(part_c.row1, vec![0]);
        assert_eq!(part_c.row2, vec![2]);
        assert_eq!(part_c.overflow, vec![1, 3, 4, 5, 6]);

        // Filter + layout together at fixed width (1100px macOS 1x) with 3 unhidden + 1 hidden:
        // switching among the 3 unhidden accounts keeps row count = 1 invariant;
        // selecting the hidden account temporarily adds it (wrapping to 2 rows), and switching
        // away removes it and collapses back to 1 row.
        let four_with_hidden = vec![
            synthetic_summary("a", false),
            synthetic_summary("b", false),
            synthetic_summary("c", false),
            synthetic_summary("h", true),
        ];
        let avail_1100 = 1100. - (MACOS_LEADING_INSET + RIGHT_PADDING);
        for unhidden_id in ["a", "b", "c"] {
            let (vis, sel_ix) = visible_tabs_and_selected(&four_with_hidden, unhidden_id);
            let layout = TitleBarLayout::compute(avail_1100, avail_1100, 1.0, vis.len());
            let p = partition_tabs(vis.len(), sel_ix, layout.row1_count, layout.row2_count);
            assert_eq!(vis.len(), 3);
            assert_eq!(layout.row_count(), 1);
            assert_eq!(p.row1.len(), 3);
            assert!(p.row2.is_empty());
        }
        let (vis_h, sel_h) = visible_tabs_and_selected(&four_with_hidden, "h");
        let layout_h = TitleBarLayout::compute(avail_1100, avail_1100, 1.0, vis_h.len());
        let p_h = partition_tabs(vis_h.len(), sel_h, layout_h.row1_count, layout_h.row2_count);
        assert_eq!(vis_h.len(), 4);
        assert_eq!(layout_h.row_count(), 2);
        assert!(p_h.row1.contains(&sel_h.unwrap()) || p_h.row2.contains(&sel_h.unwrap()));
        // Switching back to an unhidden account collapses immediately to 1 row.
        let (vis_back, _) = visible_tabs_and_selected(&four_with_hidden, "b");
        let layout_back = TitleBarLayout::compute(avail_1100, avail_1100, 1.0, vis_back.len());
        assert_eq!(layout_back.row_count(), 1);

        // Same hidden-account exception for 2 unhidden + 1 hidden at 1000px macOS:
        // starting on the selected hidden account occupies 2 rows; switching away to
        // either unhidden account removes the hidden tab and collapses to 1 row.
        let three_with_hidden = vec![
            synthetic_summary("a", false),
            synthetic_summary("b", false),
            synthetic_summary("h", true),
        ];
        let avail_1000 = 1000. - (MACOS_LEADING_INSET + RIGHT_PADDING);
        let (vis_h3, _) = visible_tabs_and_selected(&three_with_hidden, "h");
        assert_eq!(
            TitleBarLayout::compute(avail_1000, avail_1000, 1.0, vis_h3.len()).row_count(),
            2
        );
        for unhidden_id in ["a", "b"] {
            let (vis_u3, _) = visible_tabs_and_selected(&three_with_hidden, unhidden_id);
            assert_eq!(
                TitleBarLayout::compute(avail_1000, avail_1000, 1.0, vis_u3.len()).row_count(),
                1
            );
        }

        // Switching between any non-hidden visible/overflow accounts at fixed width keeps row count constant.
        let layout = TitleBarLayout::compute(640. - 110., 640. - 110., 1.0, 6);
        assert_eq!(layout.row_count(), 2);
        assert!(layout.overflow_count > 0);
        for sel_ix in 0..6 {
            let p = partition_tabs(6, Some(sel_ix), layout.row1_count, layout.row2_count);
            assert!(
                p.row1.contains(&sel_ix) || p.row2.contains(&sel_ix),
                "selected index {sel_ix} must stay visible: {p:?}"
            );
            assert!(!p.overflow.contains(&sel_ix));
            assert_eq!(p.overflow.len(), layout.overflow_count);
        }

        // Accessible labels include account identity so same-name accounts on different
        // homeservers are distinguishable to assistive technology.
        let mut same_a = synthetic_summary("a1", false);
        same_a.display_name = Some("Alice".into());
        same_a.account_key = Some("@alice:alpha.example".into());
        same_a.homeserver = Some("https://alpha.example".into());
        let mut same_b = synthetic_summary("a2", false);
        same_b.display_name = Some("Alice".into());
        same_b.account_key = Some("@alice:beta.example".into());
        same_b.homeserver = Some("https://beta.example".into());
        let label_a = tab_accessible_label(&same_a);
        let label_b = tab_accessible_label(&same_b);
        assert_ne!(label_a, label_b);
        assert!(label_a.contains("@alice:alpha.example"));
        assert!(label_b.contains("@alice:beta.example"));

        // More accounts text exists in every shipped language catalogue.
        crate::i18n::assert_in_every_catalogue("accountTabs.moreAccounts");
    }
}
