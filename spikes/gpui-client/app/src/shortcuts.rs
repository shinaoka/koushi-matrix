//! Keyboard shortcuts of the shipping client, as one table that drives the key
//! bindings, the menu bar and the Keyboard list in Settings.

use std::rc::Rc;

use gpui_kit::{
    component::{ActiveTheme as _, h_flex, input, v_flex},
    *,
};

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

    fn title(self) -> &'static str {
        match self {
            Self::Composer => "Composer",
            Self::Room => "Room",
            Self::RoomList => "Room list",
            Self::Navigation => "Navigation",
            Self::Autocomplete => "Autocomplete",
            Self::Accessibility => "Accessibility",
        }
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
    OpenSettings,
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
    pub label: &'static str,
    /// Alternatives separated by `|`; the first one is shown. Empty: none here.
    pub mac: &'static str,
    pub other: &'static str,
    pub binding: Binding,
    pub scope: Scope,
    pub menu: Option<MenuArea>,
    /// Also bound inside text inputs. False where the input's own meaning of
    /// the key (Ctrl+Home to the start of the text) has to stay.
    pub in_input: bool,
}

const fn command(
    id: &'static str,
    category: Category,
    label: &'static str,
    mac: &'static str,
    other: &'static str,
    command: Command,
) -> Shortcut {
    Shortcut {
        id,
        category,
        label,
        mac,
        other,
        binding: Binding::Command(command),
        scope: Scope::Window,
        menu: None,
        in_input: true,
    }
}

const fn builtin(
    id: &'static str,
    category: Category,
    label: &'static str,
    keys: &'static str,
) -> Shortcut {
    Shortcut {
        id,
        category,
        label,
        mac: keys,
        other: keys,
        binding: Binding::Builtin,
        scope: Scope::Window,
        menu: None,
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

    const fn text_keys(mut self) -> Self {
        self.in_input = false;
        self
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
    builtin("sendMessage", Composer, "Send message", "enter"),
    builtin("newLine", Composer, "New line", "shift-enter"),
    command(
        "formatBold",
        Composer,
        "Bold",
        "cmd-b",
        "ctrl-b",
        Command::FormatBold,
    ),
    command(
        "formatItalics",
        Composer,
        "Italic",
        "cmd-i",
        "ctrl-i",
        Command::FormatItalic,
    ),
    command(
        "formatLink",
        Composer,
        "Link",
        "cmd-shift-l",
        "ctrl-shift-l",
        Command::FormatLink,
    ),
    command(
        "formatCode",
        Composer,
        "Code",
        "cmd-e",
        "ctrl-e",
        Command::FormatCode,
    ),
    command(
        "formatQuote",
        Composer,
        "Quote",
        "cmd-shift->|cmd-shift-.",
        "ctrl-shift->|ctrl-shift-.",
        Command::FormatQuote,
    ),
    builtin(
        "cancelReplyOrEdit",
        Composer,
        "Cancel reply or edit",
        "escape",
    ),
    command(
        "uploadFile",
        Room,
        "Upload file",
        "cmd-shift-u",
        "ctrl-shift-u",
        Command::UploadFile,
    ),
    command(
        "searchInRoom",
        Room,
        "Search",
        "cmd-f",
        "ctrl-f",
        Command::SearchInRoom,
    ),
    command(
        "jumpToOldestUnread",
        Room,
        "Jump to oldest unread message",
        "shift-pageup",
        "shift-pageup",
        Command::JumpToOldestUnread,
    ),
    command(
        "scrollTimelineUp",
        Room,
        "Scroll timeline up",
        "pageup",
        "pageup",
        Command::PageUp,
    ),
    command(
        "scrollTimelineDown",
        Room,
        "Scroll timeline down",
        "pagedown",
        "pagedown",
        Command::PageDown,
    ),
    command(
        "jumpToFirstMessage",
        Room,
        "Jump to first loaded message",
        "ctrl-home",
        "ctrl-home",
        Command::JumpToFirstMessage,
    )
    .text_keys(),
    command(
        "jumpToLatestMessage",
        Room,
        "Jump to latest message",
        "ctrl-end",
        "ctrl-end",
        Command::JumpToLatestMessage,
    )
    .text_keys(),
    builtin(
        "selectRoomInRoomList",
        RoomList,
        "Open the focused room",
        "enter",
    ),
    command(
        "filterRooms",
        Navigation,
        "Filter rooms",
        "cmd-k",
        "ctrl-k",
        Command::FilterRooms,
    ),
    command(
        "toggleRightPanel",
        Navigation,
        "Toggle right panel",
        "cmd-.",
        "ctrl-.",
        Command::ToggleRightPanel,
    )
    .menu(MenuArea::View),
    command(
        "toggleSpacePanel",
        Navigation,
        "Toggle sidebar",
        "cmd-shift-d",
        "ctrl-shift-d",
        Command::ToggleSpacePanel,
    )
    .menu(MenuArea::View),
    command(
        "toggleFullscreen",
        Navigation,
        "Toggle full screen",
        "ctrl-cmd-f",
        "f11",
        Command::ToggleFullscreen,
    )
    .app(MenuArea::View),
    command(
        "zoomIn",
        Navigation,
        "Zoom in",
        "cmd-=|cmd-+|cmd-shift-=",
        "ctrl-=|ctrl-+|ctrl-shift-=",
        Command::ZoomIn,
    )
    .app(MenuArea::View),
    command(
        "zoomOut",
        Navigation,
        "Zoom out",
        "cmd--",
        "ctrl--",
        Command::ZoomOut,
    )
    .app(MenuArea::View),
    command(
        "resetZoom",
        Navigation,
        "Actual size",
        "cmd-0",
        "ctrl-0",
        Command::ResetZoom,
    )
    .app(MenuArea::View),
    command(
        "openAppSettings",
        Navigation,
        "Settings",
        "cmd-,",
        "ctrl-,",
        Command::OpenSettings,
    )
    .app(MenuArea::App),
    command(
        "goHome",
        Navigation,
        "Go home",
        "ctrl-alt-h",
        "ctrl-alt-h",
        Command::GoHome,
    )
    .menu(MenuArea::Window),
    command(
        "selectPreviousRoom",
        Navigation,
        "Previous room",
        "alt-up",
        "alt-up",
        Command::PreviousRoom,
    )
    .menu(MenuArea::Window),
    command(
        "selectNextRoom",
        Navigation,
        "Next room",
        "alt-down",
        "alt-down",
        Command::NextRoom,
    )
    .menu(MenuArea::Window),
    command(
        "selectPreviousUnreadRoom",
        Navigation,
        "Previous unread room",
        "alt-shift-up",
        "alt-shift-up",
        Command::PreviousUnreadRoom,
    )
    .menu(MenuArea::Window),
    command(
        "selectNextUnreadRoom",
        Navigation,
        "Next unread room",
        "alt-shift-down",
        "alt-shift-down",
        Command::NextUnreadRoom,
    )
    .menu(MenuArea::Window),
    command(
        "previousVisitedRoomOrSpace",
        Navigation,
        "Back",
        "cmd-[",
        "",
        Command::VisitedBack,
    )
    .menu(MenuArea::View),
    command(
        "nextVisitedRoomOrSpace",
        Navigation,
        "Forward",
        "cmd-]",
        "",
        Command::VisitedForward,
    )
    .menu(MenuArea::View),
    builtin(
        "cancelAutocomplete",
        Autocomplete,
        "Close suggestions",
        "escape",
    ),
    builtin(
        "nextAutocompleteSelection",
        Autocomplete,
        "Next suggestion",
        "down",
    ),
    builtin(
        "previousAutocompleteSelection",
        Autocomplete,
        "Previous suggestion",
        "up",
    ),
    builtin(
        "closeDialogOrMenu",
        Accessibility,
        "Close dialog or menu",
        "escape",
    ),
    builtin("activateButton", Accessibility, "Activate button", "enter"),
    command(
        "nextLandmark",
        Accessibility,
        "Next area",
        "f6",
        "f6",
        Command::NextLandmark,
    ),
    command(
        "previousLandmark",
        Accessibility,
        "Previous area",
        "shift-f6",
        "shift-f6",
        Command::PreviousLandmark,
    ),
    command("quit", Navigation, "Quit", "cmd-q", "ctrl-q", Command::Quit).app(MenuArea::App),
];

/// Ids of the shipping client that this client does not have, and why.
pub const NOT_PORTED: &[(&str, &str)] = &[
    (
        "togglePreview",
        "The shipping client's Markdown preview has no counterpart here.",
    ),
    (
        "previousRoomInList",
        "Arrow navigation inside the room list belongs to the sidebar; Alt+Up steps rooms.",
    ),
    (
        "nextRoomInList",
        "Arrow navigation inside the room list belongs to the sidebar; Alt+Down steps rooms.",
    ),
    (
        "collapseRoomListSection",
        "Sections collapse with their header; there is no row cursor to act on.",
    ),
    (
        "expandRoomListSection",
        "Sections expand with their header; there is no row cursor to act on.",
    ),
    ("toggleMicrophone", "Calls are out of scope."),
];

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
        for keys in shortcut.bindings(is_mac()) {
            let contexts = [None]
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
    out
}

pub fn menus() -> Vec<Menu> {
    let command_item = |shortcut: &Shortcut| {
        let Binding::Command(command) = shortcut.binding else {
            unreachable!("only commands are in menus")
        };
        MenuItem::Action {
            name: shortcut.label.into(),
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
        name: name.into(),
        action,
        os_action: Some(os_action),
        checked: false,
        disabled: false,
    };
    let mut app = area(MenuArea::App);
    // Settings first, then Quit.
    app.sort_by_key(|item| matches!(item, MenuItem::Action { name, .. } if name == "Quit"));
    vec![
        Menu::new("Koushi GPUI").items(app),
        Menu::new("Edit").items([
            os("Undo", Box::new(input::Undo), OsAction::Undo),
            os("Redo", Box::new(input::Redo), OsAction::Redo),
            MenuItem::separator(),
            os("Cut", Box::new(input::Cut), OsAction::Cut),
            os("Copy", Box::new(input::Copy), OsAction::Copy),
            os("Paste", Box::new(input::Paste), OsAction::Paste),
            os(
                "Select All",
                Box::new(input::SelectAll),
                OsAction::SelectAll,
            ),
        ]),
        Menu::new("View").items(area(MenuArea::View)),
        Menu::new("Window").items(area(MenuArea::Window)),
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

/// Binds the keys, installs the action handlers and the menu bar. Call it once,
/// after `gpui_kit::init`, so that these bindings come after the inputs' own.
pub fn init(cx: &mut App) {
    let bindings = key_bindings(cx);
    cx.bind_keys(bindings);
    register_handlers(cx);
    cx.set_menus(menus());
}

/// The Keyboard section of Settings.
pub fn keyboard_list(cx: &App) -> Div {
    let mac = is_mac();
    let theme = cx.theme();
    let (muted, border) = (theme.muted_foreground, theme.border);
    let mut list = v_flex().gap_3();
    for category in Category::ALL {
        let rows: Vec<_> = SHORTCUTS
            .iter()
            .filter(|shortcut| shortcut.category == category)
            .collect();
        if rows.is_empty() {
            continue;
        }
        let mut group = v_flex().gap_1().child(
            div()
                .text_xs()
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(muted)
                .child(category.title()),
        );
        for shortcut in rows {
            group = group.child(
                h_flex()
                    .gap_3()
                    .text_sm()
                    .child(div().flex_1().min_w_0().truncate().child(shortcut.label))
                    .child(
                        div()
                            .flex_none()
                            .px_1p5()
                            .rounded_sm()
                            .border_1()
                            .border_color(border)
                            .text_xs()
                            .child(shortcut.display(mac)),
                    ),
            );
        }
        list = list.child(group);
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
                    let parsed = format!("{:?}{}", stroke.modifiers, stroke.key);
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
    fn display_reads_like_a_label() {
        assert_eq!(display_keys("cmd-shift-l", true), "Cmd+Shift+L");
        assert_eq!(display_keys("ctrl-shift-l", false), "Ctrl+Shift+L");
        assert_eq!(display_keys("alt-up", true), "Opt+Up");
        assert_eq!(display_keys("cmd--", false), "Ctrl+-");
    }
}
