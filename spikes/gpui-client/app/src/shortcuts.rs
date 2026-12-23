//! Keyboard shortcuts of the shipping client, as one table that drives the key
//! bindings, the menu bar and the Keyboard list in Settings.

use std::rc::Rc;

use gpui_kit::{
    component::{ActiveTheme as _, h_flex, input, v_flex},
    prelude::FluentBuilder as _,
    *,
};

use crate::i18n::t;

/// Where a shortcut belongs in the Keyboard list; the shipping client's groups.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Category {
    Composer,
    Room,
    RoomList,
    Navigation,
    Autocomplete,
    Accessibility,
}

impl Category {
    const ALL: [Category; 6] = [
        Self::Composer,
        Self::Room,
        Self::RoomList,
        Self::Navigation,
        Self::Autocomplete,
        Self::Accessibility,
    ];

    fn title(self) -> SharedString {
        t(match self {
            Self::Composer => "shortcut.categoryComposer",
            Self::Room => "shortcut.categoryRoom",
            Self::RoomList => "shortcut.categoryRoomList",
            Self::Navigation => "shortcut.categoryNavigation",
            Self::Autocomplete => "shortcut.categoryAutocomplete",
            Self::Accessibility => "shortcut.categoryAccessibility",
        })
    }
}

/// Whether a dialog being open blocks the shortcut.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Scope {
    /// Only while no dialog is open.
    Window,
    /// Always: settings, zoom, fullscreen, quit.
    App,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MenuArea {
    App,
    View,
    Window,
}

macro_rules! commands {
    ($($name:ident),* $(,)?) => {
        actions!(koushi, [$($name),*]);

        /// What a shortcut asks the window to do.
        #[derive(Clone, Copy, Debug, PartialEq, Eq)]
        pub enum Command {
            $($name),*
        }

        impl Command {
            pub fn action(self) -> Box<dyn Action> {
                match self {
                    $(Self::$name => Box::new($name)),*
                }
            }
        }

        fn register_handlers(cx: &mut App) {
            $(cx.on_action(|_: &$name, cx| dispatch(cx, Command::$name));)*
        }
    };
}

commands!(
    Quit,
    CloseWindow,
    OpenSettings,
    OpenAccountSettings,
    SignOut,
    About,
    ShowHelp,
    CheckForUpdates,
    ImportElementKeys,
    SearchInRoom,
    FilterRooms,
    PreviousRoom,
    NextRoom,
    PreviousUnreadRoom,
    NextUnreadRoom,
    VisitedBack,
    VisitedForward,
    GoHome,
    PageUp,
    PageDown,
    JumpToOldestUnread,
    JumpToFirstMessage,
    JumpToLatestMessage,
    ToggleRightPanel,
    ToggleSpacePanel,
    UploadFile,
    ZoomIn,
    ZoomOut,
    ResetZoom,
    ToggleFullscreen,
    NextLandmark,
    PreviousLandmark,
    FormatBold,
    FormatItalic,
    FormatLink,
    FormatCode,
    FormatQuote,
    TogglePreview,
    RoomListPrevious,
    RoomListNext,
    RoomListOpen,
    RoomListCollapse,
    RoomListExpand,
);

/// How a shortcut is carried out.
#[derive(Clone, Copy, Debug)]
pub enum Binding {
    /// An app command on a key binding.
    Command(Command),
    /// Handled by the focused control itself (the composer or a kit widget).
    Builtin,
}

pub struct Shortcut {
    /// The id of the shipping client's `domain/shortcuts.ts`.
    pub id: &'static str,
    pub category: Category,
    /// Alternatives separated by `|`; the first one is shown. Empty: none here.
    pub mac: &'static str,
    pub other: &'static str,
    pub binding: Binding,
    pub scope: Scope,
    pub menu: Option<MenuArea>,
    /// The key context the binding is limited to (`RoomList`: the focused room
    /// list). `None`: everywhere.
    pub context: Option<&'static str>,
    /// Also bound inside text inputs. False where the input's own meaning of
    /// the key (Ctrl+Home to the start of the text) has to stay.
    pub in_input: bool,
}

const fn command(
    id: &'static str,
    category: Category,
    mac: &'static str,
    other: &'static str,
    command: Command,
) -> Shortcut {
    Shortcut {
        id,
        category,
        mac,
        other,
        binding: Binding::Command(command),
        scope: Scope::Window,
        menu: None,
        context: None,
        in_input: true,
    }
}

const fn builtin(id: &'static str, category: Category, keys: &'static str) -> Shortcut {
    Shortcut {
        id,
        category,
        mac: keys,
        other: keys,
        binding: Binding::Builtin,
        scope: Scope::Window,
        menu: None,
        context: None,
        in_input: false,
    }
}

impl Shortcut {
    const fn app(mut self, menu: MenuArea) -> Self {
        self.scope = Scope::App;
        self.menu = Some(menu);
        self
    }

    const fn menu(mut self, menu: MenuArea) -> Self {
        self.menu = Some(menu);
        self
    }

    /// Bound only inside the key context `name`, and not in text inputs.
    const fn within(mut self, name: &'static str) -> Self {
        self.context = Some(name);
        self.in_input = false;
        self
    }

    const fn text_keys(mut self) -> Self {
        self.in_input = false;
        self
    }

    /// The label in the language in use: the shipping client's message of the
    /// same id, or the menu wording where the menu has its own.
    pub fn text(&self) -> SharedString {
        let menu = match self.id {
            "zoomIn" => Some("menu.zoomIn"),
            "zoomOut" => Some("menu.zoomOut"),
            "resetZoom" => Some("menu.actualSize"),
            "toggleFullscreen" => Some("menu.toggleFullscreen"),
            "openAppSettings" => Some("menu.appSettings"),
            "quit" => Some("menu.quit"),
            _ => None,
        };
        match menu {
            Some(id) => t(id),
            None => t(&format!("shortcut.{}", self.id)),
        }
    }

    fn keys(&self, mac: bool) -> &'static str {
        if mac { self.mac } else { self.other }
    }

    /// The alternatives bound on this platform.
    pub fn bindings(&self, mac: bool) -> impl Iterator<Item = &'static str> {
        self.keys(mac).split('|').filter(|keys| !keys.is_empty())
    }

    /// The text shown for the first binding, as `Cmd+Shift+L`.
    pub fn display(&self, mac: bool) -> String {
        self.bindings(mac)
            .next()
            .map(|keys| display_keys(keys, mac))
            .unwrap_or_else(|| "–".to_owned())
    }
}

fn display_keys(keys: &str, mac: bool) -> String {
    // The key is whatever follows the last modifier; it can be `-` itself.
    let mut rest = keys;
    let mut parts: Vec<(u8, &str)> = Vec::new();
    'modifiers: loop {
        for (name, rank, mac_name, other_name) in [
            ("ctrl-", 0, "Ctrl", "Ctrl"),
            ("cmd-", 1, "Cmd", "Ctrl"),
            ("alt-", 2, "Opt", "Alt"),
            ("shift-", 3, "Shift", "Shift"),
        ] {
            if let Some(stripped) = rest.strip_prefix(name) {
                parts.push((rank, if mac { mac_name } else { other_name }));
                rest = stripped;
                continue 'modifiers;
            }
        }
        break;
    }
    parts.sort();
    let mut parts: Vec<String> = parts.into_iter().map(|(_, name)| name.to_owned()).collect();
    let key = match rest {
        "up" => "Up".to_owned(),
        "down" => "Down".to_owned(),
        "left" => "Left".to_owned(),
        "right" => "Right".to_owned(),
        "pageup" => "PageUp".to_owned(),
        "pagedown" => "PageDown".to_owned(),
        "home" => "Home".to_owned(),
        "end" => "End".to_owned(),
        "enter" => "Enter".to_owned(),
        "escape" => "Esc".to_owned(),
        other => other.to_uppercase(),
    };
    parts.push(key);
    parts.join("+")
}

use Category::*;

/// Every shortcut of the shipping client that this client has.
pub const SHORTCUTS: &[Shortcut] = &[
    builtin("sendMessage", Composer, "enter"),
    builtin("newLine", Composer, "shift-enter"),
    command(
        "formatBold",
        Composer,
        "cmd-b",
        "ctrl-b",
        Command::FormatBold,
    ),
    command(
        "formatItalics",
        Composer,
        "cmd-i",
        "ctrl-i",
        Command::FormatItalic,
    ),
    command(
        "formatLink",
        Composer,
        "cmd-shift-l",
        "ctrl-shift-l",
        Command::FormatLink,
    ),
    command(
        "formatCode",
        Composer,
        "cmd-e",
        "ctrl-e",
        Command::FormatCode,
    ),
    command(
        "formatQuote",
        Composer,
        "cmd-shift->|cmd-shift-.",
        "ctrl-shift->|ctrl-shift-.",
        Command::FormatQuote,
    ),
    builtin("cancelReplyOrEdit", Composer, "escape"),
    command(
        "togglePreview",
        Composer,
        "cmd-shift-p",
        "ctrl-shift-p",
        Command::TogglePreview,
    ),
    command(
        "uploadFile",
        Room,
        "cmd-shift-u",
        "ctrl-shift-u",
        Command::UploadFile,
    ),
    command(
        "searchInRoom",
        Room,
        "cmd-f",
        "ctrl-f",
        Command::SearchInRoom,
    ),
    command(
        "jumpToOldestUnread",
        Room,
        "shift-pageup",
        "shift-pageup",
        Command::JumpToOldestUnread,
    ),
    command(
        "scrollTimelineUp",
        Room,
        "pageup",
        "pageup",
        Command::PageUp,
    ),
    command(
        "scrollTimelineDown",
        Room,
        "pagedown",
        "pagedown",
        Command::PageDown,
    ),
    command(
        "jumpToFirstMessage",
        Room,
        "ctrl-home",
        "ctrl-home",
        Command::JumpToFirstMessage,
    )
    .text_keys(),
    command(
        "jumpToLatestMessage",
        Room,
        "ctrl-end",
        "ctrl-end",
        Command::JumpToLatestMessage,
    )
    .text_keys(),
    command(
        "selectRoomInRoomList",
        RoomList,
        "enter",
        "enter",
        Command::RoomListOpen,
    )
    .within("RoomList"),
    command(
        "previousRoomInList",
        RoomList,
        "up",
        "up",
        Command::RoomListPrevious,
    )
    .within("RoomList"),
    command(
        "nextRoomInList",
        RoomList,
        "down",
        "down",
        Command::RoomListNext,
    )
    .within("RoomList"),
    command(
        "collapseRoomListSection",
        RoomList,
        "left",
        "left",
        Command::RoomListCollapse,
    )
    .within("RoomList"),
    command(
        "expandRoomListSection",
        RoomList,
        "right",
        "right",
        Command::RoomListExpand,
    )
    .within("RoomList"),
    command(
        "filterRooms",
        Navigation,
        "cmd-k",
        "ctrl-k",
        Command::FilterRooms,
    ),
    command(
        "toggleRightPanel",
        Navigation,
        "cmd-.",
        "ctrl-.",
        Command::ToggleRightPanel,
    )
    .menu(MenuArea::View),
    command(
        "toggleSpacePanel",
        Navigation,
        "cmd-shift-d",
        "ctrl-shift-d",
        Command::ToggleSpacePanel,
    )
    .menu(MenuArea::View),
    command(
        "toggleFullscreen",
        Navigation,
        "ctrl-cmd-f",
        "f11",
        Command::ToggleFullscreen,
    )
    .app(MenuArea::View),
    command(
        "zoomIn",
        Navigation,
        "cmd-=|cmd-+|cmd-shift-=",
        "ctrl-=|ctrl-+|ctrl-shift-=",
        Command::ZoomIn,
    )
    .app(MenuArea::View),
    command("zoomOut", Navigation, "cmd--", "ctrl--", Command::ZoomOut).app(MenuArea::View),
    command(
        "resetZoom",
        Navigation,
        "cmd-0",
        "ctrl-0",
        Command::ResetZoom,
    )
    .app(MenuArea::View),
    command(
        "openAppSettings",
        Navigation,
        "cmd-,",
        "ctrl-,",
        Command::OpenSettings,
    )
    .app(MenuArea::App),
    command(
        "goHome",
        Navigation,
        "ctrl-alt-h",
        "ctrl-alt-h",
        Command::GoHome,
    )
    .menu(MenuArea::Window),
    command(
        "selectPreviousRoom",
        Navigation,
        "alt-up",
        "alt-up",
        Command::PreviousRoom,
    )
    .menu(MenuArea::Window),
    command(
        "selectNextRoom",
        Navigation,
        "alt-down",
        "alt-down",
        Command::NextRoom,
    )
    .menu(MenuArea::Window),
    command(
        "selectPreviousUnreadRoom",
        Navigation,
        "alt-shift-up",
        "alt-shift-up",
        Command::PreviousUnreadRoom,
    )
    .menu(MenuArea::Window),
    command(
        "selectNextUnreadRoom",
        Navigation,
        "alt-shift-down",
        "alt-shift-down",
        Command::NextUnreadRoom,
    )
    .menu(MenuArea::Window),
    command(
        "previousVisitedRoomOrSpace",
        Navigation,
        "cmd-[",
        "",
        Command::VisitedBack,
    )
    .menu(MenuArea::View),
    command(
        "nextVisitedRoomOrSpace",
        Navigation,
        "cmd-]",
        "",
        Command::VisitedForward,
    )
    .menu(MenuArea::View),
    builtin("cancelAutocomplete", Autocomplete, "escape"),
    builtin("nextAutocompleteSelection", Autocomplete, "down"),
    builtin("previousAutocompleteSelection", Autocomplete, "up"),
    builtin("closeDialogOrMenu", Accessibility, "escape"),
    builtin("activateButton", Accessibility, "enter"),
    command(
        "nextLandmark",
        Accessibility,
        "f6",
        "f6",
        Command::NextLandmark,
    ),
    command(
        "previousLandmark",
        Accessibility,
        "shift-f6",
        "shift-f6",
        Command::PreviousLandmark,
    ),
    command("quit", Navigation, "cmd-q", "ctrl-q", Command::Quit).app(MenuArea::App),
];

/// Ids of the shipping client that this client does not have, and why.
pub const NOT_PORTED: &[(&str, &str)] = &[("toggleMicrophone", "Calls are out of scope.")];

fn is_mac() -> bool {
    cfg!(target_os = "macos")
}

/// Key bindings for every shortcut, a second time inside text inputs where the
/// shortcut has to win over the input's own binding of that key.
pub fn key_bindings(cx: &App) -> Vec<KeyBinding> {
    let input_context = KeyBindingContextPredicate::parse("Input").ok().map(Rc::new);
    let mut out = Vec::new();
    for shortcut in SHORTCUTS {
        let Binding::Command(command) = shortcut.binding else {
            continue;
        };
        let base = shortcut
            .context
            .and_then(|name| KeyBindingContextPredicate::parse(name).ok())
            .map(Rc::new);
        for keys in shortcut.bindings(is_mac()) {
            let contexts = [base.clone()]
                .into_iter()
                .chain(shortcut.in_input.then(|| input_context.clone()));
            for context in contexts {
                if let Ok(binding) =
                    KeyBinding::load(keys, command.action(), context, false, None, cx)
                {
                    out.push(binding);
                }
            }
        }
    }
    // The system's own key, so it is not among the shortcuts of the app.
    let close = if is_mac() { "cmd-w" } else { "ctrl-w" };
    for context in [None, input_context] {
        let action = Command::CloseWindow.action();
        out.extend(KeyBinding::load(close, action, context, false, None, cx));
    }
    out
}

/// The menu bar. `signed_in` says whether the account on show can take keys.
pub fn menus(signed_in: bool, updates: bool) -> Vec<Menu> {
    let command_item = |shortcut: &Shortcut| {
        let Binding::Command(command) = shortcut.binding else {
            unreachable!("only commands are in menus")
        };
        MenuItem::Action {
            name: shortcut.text(),
            action: command.action(),
            os_action: None,
            checked: false,
            disabled: false,
        }
    };
    let area = |area: MenuArea| -> Vec<MenuItem> {
        SHORTCUTS
            .iter()
            .filter(|shortcut| shortcut.menu == Some(area))
            .map(command_item)
            .collect()
    };
    let os = |name: &'static str, action: Box<dyn Action>, os_action: OsAction| MenuItem::Action {
        name: t(name),
        action,
        os_action: Some(os_action),
        checked: false,
        disabled: false,
    };
    let mut app = area(MenuArea::App);
    // Settings first, then Quit.
    let quit = t("menu.quit");
    app.sort_by_key(|item| matches!(item, MenuItem::Action { name, .. } if *name == quit));
    // Just before Quit. It has no key, so it is not among the shortcuts.
    let last = app.len().saturating_sub(1);
    app.insert(
        last,
        MenuItem::Action {
            name: t("action.importElementKeys"),
            action: Command::ImportElementKeys.action(),
            os_action: None,
            checked: false,
            disabled: !signed_in,
        },
    );
    // The shipped client's app menu, top to bottom; these have no keys.
    let plain = |name: &'static str, command: Command, disabled: bool| MenuItem::Action {
        name: t(name),
        action: command.action(),
        os_action: None,
        checked: false,
        disabled,
    };
    // Settings stand first here; sign-out follows them.
    app.insert(1, plain("menu.signOut", Command::SignOut, !signed_in));
    let mut top = vec![plain("menu.aboutKoushi", Command::About, false)];
    if updates {
        top.push(plain(
            "menu.checkForUpdates",
            Command::CheckForUpdates,
            false,
        ));
    }
    top.extend([
        MenuItem::separator(),
        plain(
            "menu.accountSettings",
            Command::OpenAccountSettings,
            !signed_in,
        ),
    ]);
    top.extend(app);
    vec![
        Menu::new(crate::NAME).items(top),
        Menu::new(t("menu.file")).items([MenuItem::Action {
            name: t("menu.closeWindow"),
            action: Command::CloseWindow.action(),
            os_action: None,
            checked: false,
            disabled: false,
        }]),
        Menu::new(t("menu.edit")).items([
            os("menu.undo", Box::new(input::Undo), OsAction::Undo),
            os("menu.redo", Box::new(input::Redo), OsAction::Redo),
            MenuItem::separator(),
            os("menu.cut", Box::new(input::Cut), OsAction::Cut),
            os("menu.copy", Box::new(input::Copy), OsAction::Copy),
            os("menu.paste", Box::new(input::Paste), OsAction::Paste),
            os(
                "menu.selectAll",
                Box::new(input::SelectAll),
                OsAction::SelectAll,
            ),
        ]),
        Menu::new(t("menu.view")).items(area(MenuArea::View)),
        // The shipping client has no Window menu; it holds the room steps.
        Menu::new("Window").items(area(MenuArea::Window)),
        Menu::new(t("menu.help")).items([plain("menu.koushiHelp", Command::ShowHelp, false)]),
    ]
}

/// The window the shortcuts act on.
#[derive(Clone)]
pub struct Target {
    pub window: AnyWindowHandle,
    pub app: WeakEntity<crate::app::KoushiApp>,
}

impl Global for Target {}

fn dispatch(cx: &mut App, command: Command) {
    if command == Command::Quit {
        cx.quit();
        return;
    }
    if command == Command::CloseWindow {
        crate::resident::close(cx);
        return;
    }
    let Some(target) = cx.try_global::<Target>().cloned() else {
        return;
    };
    // The window is busy dispatching the key that got here.
    cx.defer(move |cx| {
        let app = target.app.clone();
        target
            .window
            .update(cx, move |_, window, cx| {
                app.update(cx, |app, cx| app.run_command(command, window, cx))
                    .ok();
            })
            .ok();
    });
}

/// Builds the menu bar again, for when the language or the session changes.
pub fn refresh_menus(signed_in: bool, cx: &mut App) {
    cx.set_menus(menus(signed_in, crate::updates::center(cx).is_some()));
    crate::resident::relabel(cx);
}

/// Binds the keys, installs the action handlers and the menu bar. Call it once,
/// after `gpui_kit::init`, so that these bindings come after the inputs' own.
pub fn init(cx: &mut App) {
    let bindings = key_bindings(cx);
    cx.bind_keys(bindings);
    register_handlers(cx);
    cx.set_menus(menus(false, false));
}

/// The key caps of a shown binding such as `Cmd+Shift+L`; the key can be `+`.
fn caps(shown: &str) -> Vec<String> {
    let (head, last) = match shown.strip_suffix('+') {
        Some(head) => (head.trim_end_matches('+'), "+"),
        None => match shown.rsplit_once('+') {
            Some((head, last)) => (head, last),
            None => ("", shown),
        },
    };
    head.split('+')
        .filter(|part| !part.is_empty())
        .chain(std::iter::once(last))
        .map(str::to_owned)
        .collect()
}

/// The Keyboard section of Settings: per category its title and a framed
/// table, the keys as caps on the right.
pub fn keyboard_tables(cx: &App) -> Vec<(SharedString, Div)> {
    let mac = is_mac();
    let theme = cx.theme();
    let (border, hover) = (theme.border, theme.muted);
    let mono = theme.mono_font_family.clone();
    let mut list = Vec::new();
    for category in Category::ALL {
        let rows: Vec<_> = SHORTCUTS
            .iter()
            .filter(|shortcut| shortcut.category == category)
            .collect();
        if rows.is_empty() {
            continue;
        }
        let count = rows.len();
        let table = v_flex()
            .w_full()
            .rounded(px(8.))
            .border_1()
            .border_color(border)
            .children(rows.into_iter().enumerate().map(|(index, shortcut)| {
                h_flex()
                    .gap_2p5()
                    .items_center()
                    .min_h(px(44.))
                    .px(px(10.))
                    .py(px(8.))
                    .when(index + 1 < count, |this| {
                        this.border_b_1().border_color(border)
                    })
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_sm()
                            .font_weight(FontWeight::BOLD)
                            .child(shortcut.text()),
                    )
                    .child(
                        h_flex()
                            .flex_none()
                            .flex_wrap()
                            .justify_end()
                            .gap_1()
                            .children(caps(&shortcut.display(mac)).into_iter().map(|key| {
                                div()
                                    .min_w(px(24.))
                                    .px(px(6.))
                                    .py(px(3.))
                                    .rounded(px(5.))
                                    .border_1()
                                    .border_color(border)
                                    .bg(hover)
                                    .text_xs()
                                    .font_family(mono.clone())
                                    .font_weight(FontWeight::BOLD)
                                    .text_center()
                                    .child(key)
                            })),
                    )
            }));
        list.push((category.title(), table));
    }
    list
}

#[cfg(test)]
mod tests {
    use std::collections::{BTreeMap, BTreeSet};

    use super::*;

    const SHIPPING: &str = include_str!("../../../../apps/desktop/src/domain/shortcuts.ts");

    fn shipping_ids() -> Vec<&'static str> {
        SHIPPING
            .lines()
            .filter_map(|line| line.trim().strip_prefix("id: \""))
            .filter_map(|rest| rest.split('"').next())
            .collect()
    }

    #[core::prelude::v1::test]
    fn ids_are_unique() {
        let mut seen = BTreeSet::new();
        for shortcut in SHORTCUTS {
            assert!(seen.insert(shortcut.id), "{} twice", shortcut.id);
        }
    }

    #[core::prelude::v1::test]
    fn the_key_import_stands_before_quit_and_needs_a_session() {
        for signed_in in [true, false] {
            let app = menus(signed_in, true).swap_remove(0);
            let items: Vec<_> = app
                .items
                .iter()
                .filter_map(|item| match item {
                    MenuItem::Action { name, disabled, .. } => Some((name.clone(), *disabled)),
                    _ => None,
                })
                .collect();
            let [.., import, quit] = items.as_slice() else {
                panic!("too few entries")
            };
            assert_eq!(*import, (t("action.importElementKeys"), !signed_in));
            assert_eq!(quit.0, t("menu.quit"));
        }
    }

    #[core::prelude::v1::test]
    fn the_app_menu_leads_with_about_and_keeps_the_account_entries_for_a_session() {
        let entries = |signed_in: bool, updates: bool| -> Vec<(String, bool)> {
            menus(signed_in, updates)
                .swap_remove(0)
                .items
                .iter()
                .filter_map(|item| match item {
                    MenuItem::Action { name, disabled, .. } => Some((name.to_string(), *disabled)),
                    _ => None,
                })
                .collect()
        };
        let out = entries(false, true);
        assert_eq!(out[0], (t("menu.aboutKoushi").to_string(), false));
        assert_eq!(out[1], (t("menu.checkForUpdates").to_string(), false));
        for name in ["menu.accountSettings", "menu.signOut"] {
            assert!(out.contains(&(t(name).to_string(), true)), "{name}");
            assert!(entries(true, true).contains(&(t(name).to_string(), false)));
        }
        // Without an update channel there is nothing to check.
        assert!(
            !entries(true, false)
                .iter()
                .any(|(name, _)| *name == t("menu.checkForUpdates"))
        );
        let help = menus(true, true).pop().unwrap();
        assert_eq!(help.name, t("menu.help"));
    }

    #[core::prelude::v1::test]
    fn every_key_parses() {
        for shortcut in SHORTCUTS {
            for mac in [true, false] {
                for keys in shortcut.bindings(mac) {
                    Keystroke::parse(keys).unwrap_or_else(|_| panic!("{} {keys}", shortcut.id));
                }
            }
        }
    }

    #[core::prelude::v1::test]
    fn no_two_actions_share_a_key() {
        for mac in [true, false] {
            let mut owner: BTreeMap<String, &str> = BTreeMap::new();
            for shortcut in SHORTCUTS {
                for keys in shortcut.bindings(mac) {
                    // Builtins share Enter and Escape by design: the focused
                    // control decides which one applies.
                    if matches!(shortcut.binding, Binding::Builtin) {
                        continue;
                    }
                    let stroke = Keystroke::parse(keys).unwrap();
                    let parsed =
                        format!("{:?}{:?}{}", shortcut.context, stroke.modifiers, stroke.key);
                    if let Some(other) = owner.insert(parsed, shortcut.id) {
                        panic!("{other} and {} share {keys} (mac: {mac})", shortcut.id);
                    }
                }
            }
        }
    }

    #[core::prelude::v1::test]
    fn every_shipping_shortcut_is_bound_or_explained() {
        let ours: BTreeSet<_> = SHORTCUTS.iter().map(|shortcut| shortcut.id).collect();
        let skipped: BTreeSet<_> = NOT_PORTED.iter().map(|(id, _)| *id).collect();
        let ids = shipping_ids();
        assert!(ids.len() > 40, "found only {} ids", ids.len());
        for id in &ids {
            assert!(
                ours.contains(id) ^ skipped.contains(id),
                "{id} must be in exactly one of SHORTCUTS and NOT_PORTED"
            );
        }
        for id in ours.iter().chain(skipped.iter()) {
            assert!(
                ids.contains(id) || *id == "quit",
                "{id} is not a shipping id"
            );
        }
        for (id, reason) in NOT_PORTED {
            assert!(!reason.is_empty(), "{id} needs a reason");
        }
    }

    #[core::prelude::v1::test]
    fn every_shortcut_has_a_label_in_the_catalogue() {
        for shortcut in SHORTCUTS {
            assert!(!shortcut.text().is_empty(), "{}", shortcut.id);
        }
        for category in Category::ALL {
            assert!(!category.title().is_empty());
        }
    }

    #[core::prelude::v1::test]
    fn room_list_keys_only_work_in_the_room_list() {
        for id in [
            "selectRoomInRoomList",
            "previousRoomInList",
            "nextRoomInList",
            "collapseRoomListSection",
            "expandRoomListSection",
        ] {
            let shortcut = SHORTCUTS.iter().find(|s| s.id == id).unwrap();
            assert_eq!(shortcut.context, Some("RoomList"), "{id}");
            assert!(!shortcut.in_input, "{id}");
        }
    }

    #[core::prelude::v1::test]
    fn display_reads_like_a_label() {
        assert_eq!(display_keys("cmd-shift-l", true), "Cmd+Shift+L");
        assert_eq!(display_keys("ctrl-shift-l", false), "Ctrl+Shift+L");
        assert_eq!(display_keys("alt-up", true), "Opt+Up");
        assert_eq!(display_keys("cmd--", false), "Ctrl+-");
    }
}
