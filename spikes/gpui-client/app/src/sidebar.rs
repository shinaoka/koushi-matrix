//! Rooms, people and invitations.
//!
//! Sections, row bounds and counts come from Core's `SidebarModel`; this view
//! only lays them out and dispatches the commands the shipping client uses.
//! The sections are one flat, virtualised list (`rows`) that the keyboard
//! walks with a cursor.

use std::{collections::HashSet, rc::Rc, sync::Arc};

use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    base::TestTextExt as _,
    component::{
        ActiveTheme as _, Icon, IconName, Sizable as _, VirtualListScrollHandle,
        button::{Button, ButtonVariants as _},
        h_flex,
        input::{Input, InputEvent, InputState},
        menu::{ContextMenuExt as _, DropdownMenu as _, PopupMenuItem},
        scroll::ScrollableElement as _,
        spinner::Spinner,
        v_flex, v_virtual_list,
    },
    *,
};
use koushi_gpui_bridge::{
    protocol::{
        AccountCommand, AppCommand, CoreCommand, EventNavigationMissingTargetPolicy, RequestId,
        RoomCommand, SyncCommand,
    },
    state::{
        AppState, DisplayDensity, EventNavigationSource, RoomListItem, RoomListReadiness,
        RoomListSort, SIDEBAR_HOME_SCOPE_KEY, SYNC_REASON_STALLED, SettingsPatch, SidebarModel,
        SidebarSectionBound, SidebarSectionKind, SidebarSectionPatch, SpaceChildMembership,
        SyncState, compose_sidebar_for_state,
    },
};

use crate::{
    access::Access,
    avatar,
    i18n::{t, tf},
    room_dialogs,
    search::{SearchDialog, SearchEvent},
    store::Store,
    theme, ui,
};

mod header;
mod invite;
mod menu;
mod rows;

pub(crate) use header::tip as header_tip;

pub use menu::room_link;
use menu::{RoomMenu, room_menu};
use rows::{Inputs, Key, Row, Section};

/// `OpenSearch` and `OpenSettings` are never emitted: the sidebar opens both
/// dialogs itself and routes their results.
pub enum SidebarEvent {
    OpenRoom(String),
    /// The activity button: the window shows it in its main pane.
    OpenActivity,
    OpenInvites,
    OpenExplore,
    OpenSearch,
    OpenSettings,
}

/// The connection status with its reason; a reason Core does not name is left
/// out, since it may carry server text.
pub(crate) fn sync_text(plain: &str, with_reason: &str, reason: &str) -> SharedString {
    let id = match reason {
        "network_offline" => "sync.reasonNetworkOffline",
        "network_error" => "sync.reasonNetworkError",
        SYNC_REASON_STALLED => "sync.reasonStalled",
        "sync_failed_http" => "sync.reasonHttp",
        "sync_failed_auth" => "sync.reasonAuth",
        "sync_failed_store" => "sync.reasonStore",
        "sync_failed_internal" => "sync.reasonInternal",
        _ => return t(plain),
    };
    tf(with_reason, &[("reason", &t(id))])
}

/// The unread breakdown tooltip text of a sidebar room count badge.
pub fn unread_breakdown_text(room: &RoomListItem) -> SharedString {
    let id = match (room.tags.low_priority.is_some(), room.is_muted) {
        (true, true) => "room.lowPriorityMutedUnreadBreakdown",
        (true, false) => "room.lowPriorityUnreadBreakdown",
        (false, true) => "room.mutedUnreadBreakdown",
        (false, false) => "room.unreadBreakdown",
    };
    tf(
        id,
        &[
            ("main", &room.main_unread_count.to_string()),
            ("threads", &room.thread_unread_count.to_string()),
        ],
    )
}

/// Core's room-list status banner while the room list is not yet authoritative.
pub fn list_status_text(state: &AppState, model: &SidebarModel) -> Option<SharedString> {
    if state.conversation_access().list_authoritative {
        return None;
    }
    let failed = matches!(state.room_list.readiness, RoomListReadiness::Failed { .. });
    let has_provisional = !model.space_rooms.is_empty()
        || !model.global_dms.is_empty()
        || !model.sections.not_joined.is_empty();
    Some(match (has_provisional, failed) {
        (true, true) => SharedString::from(format!(
            "{} {}",
            t("roomList.provisionalCached"),
            t("roomList.failed")
        )),
        (true, false) => t("roomList.provisionalCached"),
        (false, true) => t("roomList.failed"),
        (false, false) => t("roomList.loading"),
    })
}

const SPACE_DESCRIPTION_CLAMP_LINES: usize = 3;

struct MeasuredSpaceDescription {
    overflows: bool,
    collapsed: String,
}

/// Measures a Space description against `wrap_width` using the window's active
/// text system so explicit line breaks and real word wrapping both govern the
/// 3-line clamp and Show more / Show less toggle.
fn measure_space_description(
    text: &str,
    wrap_width: Pixels,
    font_size: Pixels,
    window: &Window,
    cx: &App,
) -> MeasuredSpaceDescription {
    let normalized = if text.contains("\r\n") {
        text.replace("\r\n", "\n")
    } else {
        text.to_owned()
    };
    let run = TextRun {
        len: normalized.len(),
        font: window.text_style().font(),
        color: cx.theme().muted_foreground,
        background_color: None,
        underline: None,
        strikethrough: None,
    };
    let Ok(lines) = window.text_system().shape_text(
        SharedString::from(normalized.clone()),
        font_size,
        &[run],
        Some(wrap_width.max(px(1.))),
        None,
    ) else {
        return MeasuredSpaceDescription {
            overflows: false,
            collapsed: normalized,
        };
    };
    let mut total_visual_lines = 0usize;
    let mut remaining = SPACE_DESCRIPTION_CLAMP_LINES;
    let mut collapsed_parts: Vec<&str> = Vec::new();
    for line in &lines {
        let visual_lines = 1 + line.wrap_boundaries.len();
        total_visual_lines += visual_lines;
        if remaining > 0 {
            collapsed_parts.push(line.text.as_ref());
            remaining = remaining.saturating_sub(visual_lines);
        }
    }
    let overflows = total_visual_lines > SPACE_DESCRIPTION_CLAMP_LINES;
    let collapsed = if overflows {
        collapsed_parts.join("\n")
    } else {
        normalized
    };
    MeasuredSpaceDescription {
        overflows,
        collapsed,
    }
}

/// Whether a Space's description overflows 3 visual lines at `wrap_width` using
/// the window's real text shaping.
pub fn description_needs_toggle(text: &str, wrap_width: Pixels, window: &Window, cx: &App) -> bool {
    let font_size = rems(0.75).to_pixels(window.rem_size());
    measure_space_description(text, wrap_width, font_size, window, cx).overflows
}

/// Submits a command and reports its failure as "Could not {action}".
pub fn dispatch(
    store: &Entity<Store>,
    cx: &mut App,
    action: &'static str,
    build: impl FnOnce(RequestId) -> CoreCommand,
) {
    store.update(cx, |store, _| {
        #[cfg(feature = "local-qa")]
        let mut recorded = None;
        let request = store.bridge().send(|request_id| {
            let command = build(request_id);
            #[cfg(feature = "local-qa")]
            {
                recorded = Some(crate::store::DispatchedCommand::from_core(&command));
            }
            command
        });
        #[cfg(feature = "local-qa")]
        if let Some(command) = recorded {
            store.record_command(command);
        }
        store.watch(request, action);
    });
}

/// Asks before leaving a room, since a private room cannot be rejoined without
/// an invitation.
pub fn confirm_leave(
    store: Entity<Store>,
    room_id: String,
    name: String,
    window: &mut Window,
    cx: &mut App,
) {
    menu::confirm_leave_room(store, room_id, name, false, window, cx);
}

/// Core's add-existing-rooms rows for the selected space.
pub(crate) fn space_add_rooms(
    store: &Entity<Store>,
    cx: &App,
) -> Option<koushi_gpui_bridge::state::SpaceAddRoomsModel> {
    compose_sidebar_for_state(store.read(cx).state()).space_add_rooms
}

/// What one render laid out, kept for the rows that draw themselves later.
struct Frame {
    state: Arc<AppState>,
    model: SidebarModel,
    rows: Vec<Row>,
    keys: Vec<Option<Key>>,
    density: Density,
}

/// Row sizes of the display density, from `styles.css`: font, row, picture.
#[derive(Clone, Copy)]
pub(crate) struct Density {
    font: f32,
    row: f32,
    avatar: f32,
}

impl Density {
    fn of(density: DisplayDensity) -> Self {
        match density {
            DisplayDensity::Compact => Self {
                font: 12.,
                row: 32.,
                avatar: 20.,
            },
            DisplayDensity::Default => Self {
                font: 13.,
                row: 34.,
                avatar: 22.,
            },
            DisplayDensity::Comfortable => Self {
                font: 16.,
                row: 39.,
                avatar: 26.,
            },
        }
    }
}

/// `px` pixels at the default text size; they grow with the zoom.
pub(crate) fn r(px: f32) -> Rems {
    rems(px / 16.)
}

pub struct Sidebar {
    store: Entity<Store>,
    /// Favourites, invitations and not-joined have no persisted collapse in
    /// Core.
    collapsed_locally: HashSet<Section>,
    filter: Entity<InputState>,
    filter_text: String,
    last_scope: Option<String>,
    placeholder_language: &'static str,
    children_requested: Option<String>,
    /// The space and generation whose members were asked for.
    members_requested: Option<(String, u64)>,
    /// The row the arrow keys act on.
    cursor: Option<Key>,
    focus: FocusHandle,
    /// Whether the list had the focus when it was last drawn.
    focused: bool,
    /// An invitation Enter asked to preview; opened at the next draw.
    pending_invite: Option<String>,
    offer_shown: Rc<std::cell::Cell<bool>>,
    scroll: VirtualListScrollHandle,
    frame: Rc<Frame>,
    search_subscription: Option<Subscription>,
    /// Whether the window's main pane shows the activity list.
    activity_open: bool,
    /// Whether the active Space's sidebar description is expanded past its clamp.
    description_expanded: bool,
    /// `(space_id, topic)` of the Space description currently displayed.
    last_description_key: Option<(String, String)>,
    /// Measured inner width of the Space description block (sidebar width minus
    /// horizontal padding), updated on layout so overflow reflects the real width.
    description_width: Rc<std::cell::Cell<Option<Pixels>>>,
    /// Measured height of the sidebar column, used to cap expanded descriptions
    /// so Show less and the room list stay in view.
    sidebar_height: Rc<std::cell::Cell<Option<Pixels>>>,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<SidebarEvent> for Sidebar {}

fn row_height(row: &Row, model: &SidebarModel, density: Density) -> Rems {
    // A suggested room carries a second line.
    let room = r(density.row + 2.);
    match row {
        Row::Header(_) => r(44.),
        Row::Invite(_) => rems(2.75),
        // A suggested room carries a second line.
        Row::Room { section, index }
            if rows::items(model, *section)
                .get(*index)
                .is_some_and(|room| *section == Section::NotJoined && room.suggested) =>
        {
            rems(2.75)
        }
        Row::Room { .. } => room,
        Row::More(_) => rems(1.75),
        Row::NoMatches => rems(2.5),
    }
}

impl Sidebar {
    pub fn new(store: Entity<Store>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let observe = cx.observe(&store, |_, _, cx| cx.notify());
        let filter = crate::ui::text_input("roomList.filterConversationsPlaceholder", window, cx);
        let typing = cx.subscribe_in(&filter, window, |this, input, event, _, cx| {
            if matches!(event, InputEvent::Change) {
                this.filter_text = input.read(cx).value().to_string();
                cx.notify();
            }
        });
        let state = store.read(cx).state().clone();
        let model = compose_sidebar_for_state(&state);
        let density = Density::of(state.settings.values.appearance.density);
        Self {
            store,
            collapsed_locally: HashSet::new(),
            filter,
            filter_text: String::new(),
            last_scope: None,
            placeholder_language: crate::i18n::language_tag(),
            children_requested: None,
            members_requested: None,
            cursor: None,
            focus: cx.focus_handle(),
            focused: false,
            pending_invite: None,
            offer_shown: Rc::default(),
            scroll: VirtualListScrollHandle::new(),
            frame: Rc::new(Frame {
                state: state.clone(),
                model,
                rows: Vec::new(),
                keys: Vec::new(),
                density,
            }),
            search_subscription: None,
            activity_open: false,
            description_expanded: false,
            last_description_key: None,
            description_width: Rc::default(),
            sidebar_height: Rc::default(),
            _subscriptions: vec![observe, typing],
        }
    }

    /// The handle of the room list, for the window's landmark navigation.
    pub fn focus_handle(&self) -> &FocusHandle {
        &self.focus
    }

    pub fn set_activity_open(&mut self, open: bool, cx: &mut Context<Self>) {
        if self.activity_open != open {
            self.activity_open = open;
            cx.notify();
        }
    }

    pub fn focus_list(&self, window: &mut Window, cx: &mut App) {
        window.focus(&self.focus, cx);
    }

    pub fn open_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.open_search_in(None, None, window, cx);
    }

    /// The same, limited to the selected space.
    pub fn open_search_in_space(
        &mut self,
        space_id: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.open_search_in(None, Some(space_id), window, cx);
    }

    /// The same, with the search limited to one room.
    pub fn open_search_in_room(
        &mut self,
        room_id: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.open_search_in(Some(room_id), None, window, cx);
    }

    fn open_search_in(
        &mut self,
        room_id: Option<String>,
        space_id: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let dialog = SearchDialog::open_in(self.store.clone(), room_id, space_id, window, cx);
        self.search_subscription = Some(cx.subscribe(&dialog, |this, _, event, cx| match event {
            SearchEvent::OpenRoom(room_id) => cx.emit(SidebarEvent::OpenRoom(room_id.clone())),
            SearchEvent::OpenEvent { room_id, event_id } => {
                let (room_id, event_id) = (room_id.clone(), event_id.clone());
                dispatch(&this.store, cx, "open the message", |request_id| {
                    CoreCommand::App(AppCommand::NavigateToEvent {
                        request_id,
                        room_id,
                        event_id,
                        source: EventNavigationSource::Search,
                        missing_target_policy: EventNavigationMissingTargetPolicy::LiveFallback,
                    })
                });
            }
        }));
    }

    /// Opens the previous or next room in the order the sidebar shows,
    /// optionally skipping rooms without anything unread.
    pub fn step_room(&mut self, step: isize, unread_only: bool, cx: &mut Context<Self>) {
        let state = self.store.read(cx).state().clone();
        let model = compose_sidebar_for_state(&state);
        let active = state.navigation.active_room_id.as_deref();
        let order: Vec<&str> = [
            Section::Favourites,
            Section::Rooms,
            Section::People,
            Section::LowPriority,
        ]
        .into_iter()
        .filter(|section| !rows::is_collapsed(&model, &self.collapsed_locally, *section))
        .flat_map(|section| {
            let list = rows::items(&model, section);
            rows::visible_indices(&model, section, "")
                .into_iter()
                .map(move |index| &list[index])
                .collect::<Vec<_>>()
        })
        .filter(|row| {
            !unread_only || row.has_unread_content || Some(row.room_id.as_str()) == active
        })
        .map(|row| row.room_id.as_str())
        .collect();
        if order.is_empty() {
            return;
        }
        let current = active.and_then(|id| order.iter().position(|room| *room == id));
        let next = match current {
            Some(at) => (at as isize + step).rem_euclid(order.len() as isize) as usize,
            None if step > 0 => 0,
            None => order.len() - 1,
        };
        cx.emit(SidebarEvent::OpenRoom(order[next].to_owned()));
    }

    // The keyboard cursor of the room list.

    /// Moves the cursor one row; it starts at the open room.
    pub fn move_cursor(&mut self, step: isize, cx: &mut Context<Self>) {
        let current = self.cursor.clone().or_else(|| {
            self.frame
                .state
                .navigation
                .active_room_id
                .clone()
                .map(Key::Room)
        });
        if let Some(next) = rows::move_cursor(&self.frame.keys, current.as_ref(), step) {
            self.set_cursor(next, cx);
        }
    }

    fn set_cursor(&mut self, key: Key, cx: &mut Context<Self>) {
        if let Some(at) = self
            .frame
            .keys
            .iter()
            .position(|k| k.as_ref() == Some(&key))
        {
            self.scroll.scroll_to_item(at, ScrollStrategy::Nearest);
        }
        self.cursor = Some(key);
        cx.notify();
    }

    /// Enter: opens the room, folds the section, or shows more.
    pub fn activate_cursor(&mut self, cx: &mut Context<Self>) {
        // An invitation opens its preview, which needs the window.
        if let Some(Key::Invite(room_id)) = self.cursor.clone() {
            self.pending_invite = Some(room_id);
            cx.notify();
            return;
        }
        let Some(key) = self.cursor.clone() else {
            return;
        };
        match key {
            Key::Room(room_id) => cx.emit(SidebarEvent::OpenRoom(room_id)),
            Key::Header(section) => {
                let model = self.frame.model.clone();
                self.toggle_section(section, &model, cx);
            }
            Key::More(section) => {
                let model = self.frame.model.clone();
                self.toggle_expanded(section, &model, cx);
            }
            Key::Invite(_) => {}
        }
    }

    /// Left and Right: fold or unfold the section the cursor is in; the cursor
    /// goes to its header.
    pub fn set_cursor_section_collapsed(&mut self, collapsed: bool, cx: &mut Context<Self>) {
        let at = match &self.cursor {
            Some(key) => self.frame.keys.iter().position(|k| k.as_ref() == Some(key)),
            None => None,
        };
        let Some(section) = at.and_then(|at| rows::section_of(&self.frame.rows, at)) else {
            return;
        };
        let model = self.frame.model.clone();
        if rows::is_collapsed(&model, &self.collapsed_locally, section) != collapsed {
            self.toggle_section(section, &model, cx);
        }
        self.set_cursor(Key::Header(section), cx);
    }

    fn toggle_section(&mut self, section: Section, model: &SidebarModel, cx: &mut Context<Self>) {
        match core_kind(section) {
            Some(kind) => {
                let collapsed = !rows::is_collapsed(model, &self.collapsed_locally, section);
                self.patch_section(kind, model, cx, |patch| patch.collapsed = Some(collapsed));
            }
            None => {
                if !self.collapsed_locally.remove(&section) {
                    self.collapsed_locally.insert(section);
                }
                cx.notify();
            }
        }
    }

    fn toggle_expanded(&mut self, section: Section, model: &SidebarModel, cx: &mut Context<Self>) {
        if let (Some(kind), Some(bound)) = (core_kind(section), rows::bound(model, section)) {
            let expanded = !bound.expanded;
            self.patch_section(kind, model, cx, |patch| patch.expanded = Some(expanded));
            // The row that was activated goes away; its section stays.
            if self.cursor == Some(Key::More(section)) {
                self.cursor = Some(Key::Header(section));
            }
        }
    }

    fn patch_section(
        &self,
        kind: SidebarSectionKind,
        model: &SidebarModel,
        cx: &mut Context<Self>,
        edit: impl FnOnce(&mut SidebarSectionPatch),
    ) {
        let mut patch = SidebarSectionPatch {
            scope: model
                .active_space_id
                .clone()
                .unwrap_or_else(|| SIDEBAR_HOME_SCOPE_KEY.to_owned()),
            section: kind,
            collapsed: None,
            sort: None,
            expanded: None,
        };
        edit(&mut patch);
        dispatch(&self.store, cx, "change the room list", |request_id| {
            CoreCommand::App(AppCommand::UpdateSettings {
                request_id,
                patch: SettingsPatch {
                    sidebar_section: Some(patch),
                    ..Default::default()
                },
            })
        });
    }

    fn section_header(
        &self,
        section: Section,
        frame: &Frame,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let model = &frame.model;
        let collapsed = rows::is_collapsed(model, &self.collapsed_locally, section);
        let cursor = self.cursor_on(&Key::Header(section), cx);
        // A collapsed section keeps Core's unread count on its header.
        let unread = match section {
            Section::Rooms => model.space_unread_count,
            Section::People => model.dm_unread_count,
            _ => 0,
        };
        let title = t(section.title_id());
        let sort = match section {
            Section::Rooms => Some(model.rooms_sort),
            Section::People => Some(model.dms_sort),
            _ => None,
        };
        let model_for_click = model.clone();
        let weak = cx.entity().downgrade();
        let sort_model = model.clone();
        let add = self.section_add(section, model, cx);
        let filtering = !self.filter_text.trim().is_empty();
        let fold = (!collapsed && !filtering && rows::can_fold(model, section)).then(|| {
            let model = model.clone();
            Button::new(SharedString::from(format!("fold-{}", section.id())))
                .ghost()
                .xsmall()
                .icon(Icon::empty().path("icons/chevrons-down-up.svg"))
                .tooltip(t("roomList.showFewer"))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.toggle_expanded(section, &model, cx);
                }))
        });
        h_flex()
            .id(SharedString::from(format!("section-{}", section.id())))
            .flex_none()
            .w_full()
            .h(r(44.))
            .px(r(8.))
            .pt(r(12.))
            .gap(r(8.))
            .items_center()
            .child(
                h_flex()
                    .id(SharedString::from(format!(
                        "section-toggle-{}",
                        section.id()
                    )))
                    .test_support()
                    .role(Role::Button)
                    .aria_label(title.clone())
                    .min_w_0()
                    .h_full()
                    .gap(r(5.))
                    .items_center()
                    .rounded_md()
                    .border_1()
                    .border_color(if cursor {
                        cx.theme().ring
                    } else {
                        gpui_kit::transparent_black()
                    })
                    .text_size(r(13.))
                    .font_weight(FontWeight::BOLD)
                    .text_color(cx.theme().muted_foreground)
                    .cursor_pointer()
                    .hover(|this| this.text_color(cx.theme().foreground))
                    .child(div().min_w_0().truncate().child(title.clone()))
                    .child(
                        Icon::new(if collapsed {
                            IconName::ChevronRight
                        } else {
                            IconName::ChevronDown
                        })
                        .size_4(),
                    )
                    .when(collapsed && unread > 0, |this| {
                        this.child(count_pill(unread, theme::tokens(cx), false, cx))
                    })
                    .on_click(cx.listener(move |this, _, window, cx| {
                        window.focus(&this.focus, cx);
                        this.cursor = Some(Key::Header(section));
                        this.toggle_section(section, &model_for_click, cx)
                    })),
            )
            .children(fold)
            .child(div().flex_1())
            .children(add)
            .when_some(sort, move |this, selected| {
                let section_title = title.clone();
                this.child(
                    Button::new(SharedString::from(format!("sort-{}", section.id())))
                        .ghost()
                        .xsmall()
                        .icon(IconName::Ellipsis)
                        .tooltip(tf(
                            "roomList.sectionOptions",
                            &[("section", &section_title)],
                        ))
                        .dropdown_menu(move |menu, _, _| {
                            let kind = core_kind(section);
                            [
                                ("roomList.sortRecent", RoomListSort::RecentFirst),
                                ("roomList.sortName", RoomListSort::NormalLocale),
                            ]
                            .into_iter()
                            .fold(
                                menu.label(t("roomList.sort")),
                                |menu, (label, choice)| {
                                    let (weak, model) = (weak.clone(), sort_model.clone());
                                    menu.item(
                                        PopupMenuItem::new(t(label))
                                            .checked(selected == choice)
                                            .on_click(move |_, _, cx| {
                                                let model = model.clone();
                                                let Some(kind) = kind else { return };
                                                let _ = weak.update(cx, |this, cx| {
                                                    this.patch_section(kind, &model, cx, |patch| {
                                                        patch.sort = Some(choice)
                                                    })
                                                });
                                            }),
                                    )
                                },
                            )
                        }),
                )
            })
    }

    /// The "+" of Rooms and DMs; in a space, Rooms can also add an existing room.
    fn section_add(
        &self,
        section: Section,
        model: &SidebarModel,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let store = self.store.clone();
        let button = |id: &'static str, label: SharedString| {
            Button::new(id)
                .ghost()
                .xsmall()
                .icon(IconName::Plus)
                .tooltip(label)
        };
        match section {
            Section::People => Some(
                button("add-dm", t("workspace.newDm"))
                    .on_click(move |_, window, cx| {
                        room_dialogs::open_start_dm(store.clone(), window, cx)
                    })
                    .into_any_element(),
            ),
            Section::Rooms => {
                let space = model.active_space_id.clone();
                let label = t("action.createRoom");
                Some(match space {
                    Some(space_id) => button("add-room", label)
                        .dropdown_menu(move |menu, _, _| {
                            let (create, add) = (store.clone(), store.clone());
                            let space_id = space_id.clone();
                            menu.item(PopupMenuItem::new(t("dialog.createRoomTitle")).on_click(
                                move |_, window, cx| {
                                    room_dialogs::open_create_room(create.clone(), window, cx)
                                },
                            ))
                            .item(
                                PopupMenuItem::new(t("spaceAddRooms.action")).on_click(
                                    move |_, window, cx| {
                                        crate::spaces::open_add_existing(
                                            add.clone(),
                                            space_id.clone(),
                                            window,
                                            cx,
                                        )
                                    },
                                ),
                            )
                        })
                        .into_any_element(),
                    None => button("add-room", label)
                        .on_click(move |_, window, cx| {
                            room_dialogs::open_create_room(store.clone(), window, cx)
                        })
                        .into_any_element(),
                })
            }
            _ => {
                let _ = cx;
                None
            }
        }
    }

    fn show_more(
        &self,
        section: Section,
        bound: SidebarSectionBound,
        frame: &Frame,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let model = frame.model.clone();
        let cursor = self.cursor_on(&Key::More(section), cx);
        let count = bound.hidden_count.to_string();
        let label = tf("roomList.showMore", &[("count", &count)]);
        let title = t(section.title_id());
        let accessible = tf(
            "roomList.showMoreInSection",
            &[("count", &count), ("section", &title)],
        );
        ui::list_row(
            SharedString::from(format!("more-{}", section.id())),
            false,
            cx,
        )
        .test_support()
        .role(Role::Button)
        .aria_label(accessible)
        .h(rems(1.5))
        .min_h(rems(1.5))
        .px_3()
        .border_1()
        .border_color(if cursor {
            cx.theme().ring
        } else {
            gpui_kit::transparent_black()
        })
        .text_xs()
        .text_color(cx.theme().muted_foreground)
        .child(ui::label(label))
        .on_click(cx.listener(move |this, _, window, cx| {
            window.focus(&this.focus, cx);
            this.cursor = Some(Key::More(section));
            this.toggle_expanded(section, &model, cx);
        }))
    }

    fn invite_row(
        &self,
        invite: &koushi_gpui_bridge::state::InvitePreview,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let (accept, decline) = (invite.room_id.clone(), invite.room_id.clone());
        let (accept_store, decline_store) = (self.store.clone(), self.store.clone());
        let cursor = self.cursor_on(&Key::Invite(invite.room_id.clone()), cx);
        let inviter = invite
            .inviter_display_name
            .clone()
            .map(|inviter| tf("invite.fromInviter", &[("inviter", &inviter)]));
        ui::list_row(
            SharedString::from(format!("invite-{}", invite.room_id)),
            false,
            cx,
        )
        .test_support()
        .aria_label(tf(
            "activity.openItem",
            &[("room", invite.display_name.as_str())],
        ))
        .h(rems(2.75))
        .min_h(rems(2.75))
        .pr_1()
        .border_1()
        .border_color(if cursor {
            cx.theme().ring
        } else {
            gpui_kit::transparent_black()
        })
        .on_click({
            let (store, invite) = (self.store.clone(), invite.clone());
            cx.listener(move |this, _, window, cx| {
                window.focus(&this.focus, cx);
                this.cursor = Some(Key::Invite(invite.room_id.clone()));
                invite::open(store.clone(), invite.clone(), window, cx);
            })
        })
        .child(avatar::avatar(
            &self.store,
            invite.avatar.as_ref(),
            &invite.display_name,
            &invite.room_id,
            24.,
            cx,
        ))
        .child(
            v_flex()
                .flex_1()
                .min_w_0()
                .child(
                    div()
                        .truncate()
                        .text_sm()
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(invite.display_name.clone()),
                )
                .when_some(inviter, |this, inviter| {
                    this.child(
                        div()
                            .truncate()
                            .text_xs()
                            .text_color(cx.theme().muted_foreground)
                            .child(inviter),
                    )
                }),
        )
        .child(
            Button::new(SharedString::from(format!("accept-{accept}")))
                .ghost()
                .xsmall()
                .icon(IconName::Check)
                .tooltip(t("invite.accept"))
                .on_click(move |_, _, cx| {
                    let room_id = accept.clone();
                    dispatch(&accept_store, cx, "accept the invitation", |request_id| {
                        CoreCommand::Room(RoomCommand::AcceptInvite {
                            request_id,
                            room_id,
                        })
                    });
                }),
        )
        .child(
            Button::new(SharedString::from(format!("decline-{decline}")))
                .ghost()
                .xsmall()
                .icon(IconName::Close)
                .tooltip(t("invite.decline"))
                .on_click(move |_, _, cx| {
                    let room_id = decline.clone();
                    dispatch(&decline_store, cx, "decline the invitation", |request_id| {
                        CoreCommand::Room(RoomCommand::DeclineInvite {
                            request_id,
                            room_id,
                        })
                    });
                }),
        )
    }

    fn cursor_on(&self, key: &Key, _: &App) -> bool {
        self.focused && self.cursor.as_ref() == Some(key)
    }

    fn room_row(
        &self,
        section: Section,
        room: &RoomListItem,
        state: &AppState,
        density: Density,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let selected = state.navigation.active_room_id.as_deref() == Some(room.room_id.as_str());
        let tokens = theme::tokens(cx);
        let low_priority = room.is_muted || room.tags.low_priority.is_some();
        let access = Access::of_room(room, section == Section::People);
        let not_joined = section == Section::NotJoined;
        let unread = !room.is_muted && (room.display_count > 0 || room.has_unread_content);
        let mention = room.has_unread_mention || room.highlight_count > 0;
        let id = room.room_id.clone();
        let muted_fg = cx.theme().muted_foreground;
        let cursor = self.cursor_on(&Key::Room(room.room_id.clone()), cx);
        let summary = state.rooms.iter().find(|r| r.room_id == room.room_id);
        let marked_unread = summary.is_some_and(|summary| summary.marked_unread);
        let manual_unread_dot = room.display_count == 0 && marked_unread && !not_joined;
        let info = RoomMenu {
            room_id: room.room_id.clone(),
            name: room.display_name.clone(),
            dm: section == Section::People,
            person: crate::avatar::dm_peer(state, &room.room_id).map(str::to_owned),
            main_unread: room.main_unread_count > 0
                || summary.is_some_and(|summary| summary.marked_unread),
            latest_event_id: summary
                .and_then(|summary| summary.latest_event.as_ref())
                .map(|event| event.event_id.clone()),
            any_unread: room.display_count > 0
                || room.has_unread_content
                || room.thread_unread_count > 0,
            favourite: room.tags.favourite.is_some(),
            low_priority: room.tags.low_priority.is_some(),
            mode: state
                .room_notification_settings
                .get(&room.room_id)
                .map(|settings| settings.mode)
                .unwrap_or_default(),
            this: cx.entity().downgrade(),
        };
        let store = self.store.clone();
        let join = (not_joined && room.can_join).then(|| {
            let (store, room_id) = (self.store.clone(), room.room_id.clone());
            Button::new(SharedString::from(format!("join-{}", room.room_id)))
                .xsmall()
                .label(t("directory.join"))
                .on_click(move |_, _, cx| {
                    let room_id = room_id.clone();
                    dispatch(&store, cx, "join the room", |request_id| {
                        CoreCommand::Room(RoomCommand::JoinRoom {
                            request_id,
                            room_id,
                        })
                    });
                })
        });
        let status = (not_joined && join.is_none()).then(|| {
            t(match room.membership {
                SpaceChildMembership::Invited => "roomList.membershipInvited",
                SpaceChildMembership::Knocked => "roomList.membershipKnocked",
                SpaceChildMembership::Unknown => "roomList.membershipUnknown",
                _ => "roomList.membershipNotJoined",
            })
        });
        let suggested = not_joined && room.suggested;
        let key = Key::Room(room.room_id.clone());
        let row = ui::list_row(
            SharedString::from(format!("room-{}-{}", section.id(), room.room_id)),
            selected,
            cx,
        )
        .test_support()
        .role(Role::Button)
        .aria_label(if manual_unread_dot {
            SharedString::from(format!(
                "{}, {}",
                room.display_name,
                t("room.manuallyMarkedUnread")
            ))
        } else {
            room.display_name.clone().into()
        })
        .aria_selected(selected)
        .relative()
        .h(if suggested {
            rems(2.75)
        } else {
            r(density.row)
        })
        .min_h(r(density.row))
        .pl(r(11.))
        .pr(r(8.))
        .gap(r(8.))
        .rounded(px(6.))
        .border_1()
        .border_color(if cursor {
            cx.theme().ring
        } else {
            gpui_kit::transparent_black()
        })
        .text_size(r(density.font))
        .text_color(if selected {
            cx.theme().primary
        } else {
            muted_fg
        })
        // The blue bar of the open room.
        .when(selected, |this| {
            this.child(
                div()
                    .absolute()
                    .left_0()
                    .top_0()
                    .bottom_0()
                    .w(px(3.))
                    .rounded_l(px(6.))
                    .bg(cx.theme().primary),
            )
        })
        .child(avatar::avatar(
            &self.store,
            room.avatar.as_ref(),
            &room.display_name,
            &avatar::room_seed(self.store.read(cx).state(), &room.room_id),
            density.avatar,
            cx,
        ))
        .child(
            v_flex()
                .flex_1()
                .min_w_0()
                .child(
                    h_flex()
                        .min_w_0()
                        .gap(r(6.))
                        .items_center()
                        .child(
                            div()
                                .min_w_0()
                                .truncate()
                                .when(unread, |this| this.font_weight(FontWeight::BOLD))
                                .child(room.display_name.clone()),
                        )
                        // One compact glyph after the name; none for a DM.
                        .when(section != Section::People, |this| {
                            let (label, description) =
                                (access.label.clone(), access.description.clone());
                            this.child(
                                div()
                                    .id(SharedString::from(format!(
                                        "access-{}-{}",
                                        section.id(),
                                        room.room_id
                                    )))
                                    .flex_none()
                                    .text_color(muted_fg)
                                    .tooltip(header::tip(SharedString::from(format!(
                                        "{label}: {description}"
                                    ))))
                                    .child(access.icon().size(px(13.))),
                            )
                        }),
                )
                .when(suggested, |this| {
                    this.child(
                        div()
                            .truncate()
                            .text_xs()
                            .text_color(muted_fg)
                            .child(t("roomList.suggested")),
                    )
                }),
        )
        .when(room.display_count > 0 && !not_joined, |this| {
            let breakdown = unread_breakdown_text(room);
            this.child(
                div()
                    .id(SharedString::from(format!(
                        "unread-{}-{}",
                        section.id(),
                        room.room_id
                    )))
                    .test_support()
                    .flex_none()
                    .tooltip(header::tip(breakdown))
                    .child(count_pill(room.display_count, tokens, low_priority, cx)),
            )
        })
        .when(
            room.display_count == 0 && (unread || marked_unread) && !not_joined,
            |this| {
                this.child(
                    div()
                        .id(SharedString::from(format!(
                            "unread-dot-{}-{}",
                            section.id(),
                            room.room_id
                        )))
                        .test_support()
                        .flex_none()
                        .size(rems(0.5))
                        .rounded_full()
                        .bg(if mention {
                            cx.theme().danger
                        } else {
                            cx.theme().primary
                        })
                        .when(marked_unread, |this| {
                            this.tooltip(header::tip(t("room.manuallyMarkedUnread")))
                        }),
                )
            },
        )
        .when_some(status, |this, status| {
            this.child(div().flex_none().text_xs().child(status))
        })
        .when_some(join, |this, join| this.child(join));
        if not_joined {
            return row.into_any_element();
        }
        row.on_click(cx.listener(move |this, _, window, cx| {
            window.focus(&this.focus, cx);
            this.cursor = Some(key.clone());
            cx.emit(SidebarEvent::OpenRoom(id.clone()))
        }))
        .context_menu(move |menu, window, cx| room_menu(menu, window, cx, &store, &info))
        .into_any_element()
    }

    fn row_element(&self, frame: &Frame, at: usize, cx: &mut Context<Self>) -> AnyElement {
        // The virtual list sizes rows by what they hold; this keeps long names
        // inside the column.
        div()
            .w_full()
            .min_w_0()
            .px(r(10.))
            .overflow_hidden()
            .child(self.row_content(frame, at, cx))
            .into_any_element()
    }

    fn row_content(&self, frame: &Frame, at: usize, cx: &mut Context<Self>) -> AnyElement {
        match &frame.rows[at] {
            Row::Header(Section::Invitations) => self
                .section_header(Section::Invitations, frame, cx)
                .into_any_element(),
            Row::Header(section) => self.section_header(*section, frame, cx).into_any_element(),
            Row::Invite(index) => match frame.state.invites.get(*index) {
                Some(invite) => self.invite_row(invite, cx).into_any_element(),
                None => div().into_any_element(),
            },
            Row::Room { section, index } => match rows::items(&frame.model, *section).get(*index) {
                Some(room) => self
                    .room_row(*section, room, &frame.state, frame.density, cx)
                    .into_any_element(),
                None => div().into_any_element(),
            },
            Row::More(section) => match rows::bound(&frame.model, *section) {
                Some(bound) => self
                    .show_more(*section, bound, frame, cx)
                    .into_any_element(),
                None => div().into_any_element(),
            },
            Row::NoMatches => div()
                .h(rems(2.5))
                .px_3()
                .flex()
                .items_center()
                .text_sm()
                .text_color(cx.theme().muted_foreground)
                .child(t("roomList.noMatchingConversations"))
                .into_any_element(),
        }
    }

    fn status_line(&self, state: &AppState, cx: &mut Context<Self>) -> Option<impl IntoElement> {
        let text = match &state.sync {
            SyncState::Running => return None,
            SyncState::Starting => t("sync.starting"),
            SyncState::Reconnecting { reason } => {
                sync_text("sync.reconnecting", "sync.reconnectingWithReason", reason)
            }
            SyncState::Failed { reason } => {
                sync_text("sync.failed", "sync.failedWithReason", reason)
            }
            SyncState::Stopped => t("sync.stopped"),
        };
        let retry = state.sync.offers_retry() || matches!(state.sync, SyncState::Stopped);
        Some(
            h_flex()
                .id("sync-status")
                .flex_none()
                .w_full()
                .min_h(rems(2.25))
                .px_3()
                .py_1()
                .gap_2()
                .items_center()
                .border_t_1()
                .border_color(cx.theme().border)
                .text_xs()
                .text_color(cx.theme().muted_foreground)
                .when(!retry, |this| this.child(Spinner::new().small()))
                // Beside the button the reason needs more than one line (#2894).
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .when(!retry, |text| text.truncate())
                        .child(text),
                )
                .when(retry, |this| {
                    this.child(
                        Button::new("sync-retry")
                            .small()
                            .label(t("action.restartSync"))
                            .on_click(cx.listener(|this, _, _, cx| {
                                dispatch(&this.store, cx, "reconnect", |request_id| {
                                    CoreCommand::Sync(SyncCommand::Restart { request_id })
                                });
                            })),
                    )
                }),
        )
    }

    /// Core's status of the list as a line above it, if it is not settled.
    fn list_status(&self, state: &AppState, model: &SidebarModel) -> Option<SharedString> {
        list_status_text(state, model)
    }
}

/// The sections whose collapse and row bound Core persists.
fn core_kind(section: Section) -> Option<SidebarSectionKind> {
    match section {
        Section::Rooms => Some(SidebarSectionKind::Rooms),
        Section::People => Some(SidebarSectionKind::Dms),
        Section::LowPriority => Some(SidebarSectionKind::LowPriority),
        _ => None,
    }
}

/// The red count of a room; a low-priority room's is neutral.
pub(crate) fn count_pill(
    count: u64,
    tokens: &theme::Tokens,
    muted: bool,
    cx: &App,
) -> impl IntoElement {
    let bg = if muted {
        cx.theme().muted_foreground
    } else {
        rgb(tokens.mention).into()
    };
    div()
        .flex_none()
        .h(px(18.))
        .min_w(px(18.))
        .px(px(5.))
        .flex()
        .items_center()
        .justify_center()
        .rounded_full()
        .bg(bg)
        .text_color(white())
        .text_size(px(11.))
        .line_height(relative(1.))
        .font_weight(FontWeight::BOLD)
        .child(if count > 99 {
            "99+".to_owned()
        } else {
            count.to_string()
        })
}

impl Render for Sidebar {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.focused = self.focus.contains_focused(window, cx);
        let state = self.store.read(cx).state().clone();
        if let Some(room_id) = self.pending_invite.take()
            && let Some(invite) = state.invites.iter().find(|i| i.room_id == room_id)
        {
            let (store, invite) = (self.store.clone(), invite.clone());
            cx.defer_in(window, move |_, window, cx| {
                invite::open(store, invite, window, cx)
            });
        }
        // The placeholder was written in the language of the moment the sidebar
        // was made.
        if self.placeholder_language != crate::i18n::language_tag() {
            self.placeholder_language = crate::i18n::language_tag();
            self.filter.update(cx, |input, cx| {
                input.set_placeholder(t("roomList.filterConversationsPlaceholder"), window, cx)
            });
        }
        // The selected space's advertised children back the not-joined and
        // suggested rows. Core fences the answer by generation, so ask once
        // per generation.
        {
            use koushi_gpui_bridge::state::SpaceChildrenLoadState;
            let children = &state.space_children;
            match &children.selected_space_id {
                Some(space_id)
                    if children.load == SpaceChildrenLoadState::Idle
                        && children.children.is_empty() =>
                {
                    let key = format!("{space_id}:{}", children.generation);
                    if self.children_requested.as_deref() != Some(key.as_str()) {
                        self.children_requested = Some(key);
                        let (space_id, generation) = (space_id.clone(), children.generation);
                        dispatch(&self.store, cx, "load the space's rooms", |request_id| {
                            CoreCommand::Room(RoomCommand::LoadSpaceChildren {
                                request_id,
                                space_id,
                                generation,
                            })
                        });
                    }
                }
                None => self.children_requested = None,
                _ => {}
            }
        }
        // The header shows how many people the space has.
        let members = &state.space_members;
        let wanted = members
            .selected_space_id
            .clone()
            .map(|space_id| (space_id, members.generation));
        if self.members_requested != wanted {
            self.members_requested = wanted.clone();
            if let Some((space_id, generation)) = wanted {
                dispatch(&self.store, cx, "load the members", |request_id| {
                    CoreCommand::Room(RoomCommand::LoadSpaceMembers {
                        request_id,
                        space_id,
                        generation,
                    })
                });
            }
        }
        // Core's one-time offer of a new space's suggested rooms.
        if !matches!(
            state.space_children.suggested_offer,
            koushi_gpui_bridge::state::SuggestedRoomsOffer::None
        ) && !self.offer_shown.get()
        {
            self.offer_shown.set(true);
            let (store, shown) = (self.store.clone(), self.offer_shown.clone());
            cx.defer_in(window, move |_, window, cx| {
                crate::spaces::open_suggested_offer(store, shown, window, cx)
            });
        }
        let model = compose_sidebar_for_state(&state);

        // The text filter belongs to the space it was typed in.
        if self.last_scope != model.active_space_id {
            self.last_scope = model.active_space_id.clone();
            if !self.filter_text.is_empty() {
                self.filter_text.clear();
                self.filter
                    .update(cx, |input, cx| input.set_value("", window, cx));
            }
        }

        let rows = rows::flatten(&Inputs {
            model: &model,
            // Like the shipping client, invitations live at Home, not inside a
            // selected space.
            invites: if model.active_space_id.is_none() {
                state.invites.len()
            } else {
                0
            },
            filter: &self.filter_text,
            collapsed_locally: &self.collapsed_locally,
        });
        let invite_ids: Vec<String> = state.invites.iter().map(|i| i.room_id.clone()).collect();
        let keys = rows
            .iter()
            .map(|row| rows::key_of(row, &model, &invite_ids))
            .collect();
        let rem = window.rem_size();
        let density = Density::of(state.settings.values.appearance.density);
        let sizes: Rc<Vec<Size<Pixels>>> = Rc::new(
            rows.iter()
                .map(|row| size(px(1.), row_height(row, &model, density).to_pixels(rem)))
                .collect(),
        );
        self.frame = Rc::new(Frame {
            state: state.clone(),
            model: model.clone(),
            rows,
            keys,
            density,
        });
        let active_space_description = model.active_space_id.as_ref().and_then(|space_id| {
            state
                .spaces
                .iter()
                .find(|space| &space.space_id == space_id)
                .and_then(|space| space.topic.as_ref())
                .filter(|topic| !topic.trim().is_empty())
                .map(|topic| (space_id.clone(), topic.clone()))
        });
        if self.last_description_key != active_space_description {
            self.last_description_key = active_space_description.clone();
            self.description_expanded = false;
        }
        let status = self.list_status(&state, &model);
        let muted = cx.theme().muted_foreground;
        let desc_pad = r(28.).to_pixels(rem);
        let desc_width = self
            .description_width
            .get()
            .unwrap_or_else(|| (window.viewport_size().width - desc_pad).max(px(1.)));
        let sidebar_h = self
            .sidebar_height
            .get()
            .unwrap_or_else(|| window.viewport_size().height);
        let desc_font_size = rems(0.75).to_pixels(rem);
        let desc_line_height = rems(1.0).to_pixels(rem);
        let collapsed_max_h = desc_line_height * (SPACE_DESCRIPTION_CLAMP_LINES as f32);
        let expanded_max_h = (sidebar_h * 0.35)
            .min(rems(16.).to_pixels(rem))
            .max(collapsed_max_h);
        let size_probe = {
            let width_cell = self.description_width.clone();
            let height_cell = self.sidebar_height.clone();
            let weak = cx.weak_entity();
            canvas(
                move |bounds, window, cx| {
                    let new_h = bounds.size.height;
                    let new_w = (bounds.size.width - desc_pad).max(px(1.));
                    let changed = height_cell
                        .get()
                        .is_none_or(|h| (h - new_h).abs() > px(0.5))
                        || width_cell.get().is_none_or(|w| (w - new_w).abs() > px(0.5));
                    if changed && new_h > px(0.) && bounds.size.width > desc_pad {
                        height_cell.set(Some(new_h));
                        width_cell.set(Some(new_w));
                        window.defer(cx, move |_, cx| {
                            let _ = weak.update(cx, |_, cx| cx.notify());
                        });
                    }
                },
                |_, _, _, _| {},
            )
            .absolute()
            .size_full()
        };

        v_flex()
            .relative()
            .size_full()
            .min_w_0()
            .overflow_hidden()
            .child(size_probe)
            .child(self.header(&state, &model, cx))
            .when_some(active_space_description, |this, (_, topic)| {
                let measured =
                    measure_space_description(&topic, desc_width, desc_font_size, window, cx);
                let expandable = measured.overflows;
                let expanded = self.description_expanded;
                this.child(
                    v_flex()
                        .id("sidebar-space-description")
                        .test_support()
                        .flex_none()
                        .w_full()
                        .min_w_0()
                        .px(r(14.))
                        .pt(r(8.))
                        .gap_1()
                        .child(if expanded {
                            div()
                                .id("sidebar-space-description-text")
                                .test_support()
                                .w_full()
                                .min_w_0()
                                .child(
                                    div()
                                        .w_full()
                                        .min_w_0()
                                        .text_xs()
                                        .line_height(desc_line_height)
                                        .text_color(muted)
                                        .max_h(expanded_max_h)
                                        .overflow_y_scrollbar()
                                        .id("sidebar-space-description-scroll")
                                        .child(topic),
                                )
                                .into_any_element()
                        } else {
                            div()
                                .id("sidebar-space-description-text")
                                .test_support()
                                .w_full()
                                .min_w_0()
                                .text_xs()
                                .line_height(desc_line_height)
                                .text_color(muted)
                                .max_h(collapsed_max_h)
                                .overflow_hidden()
                                .child(measured.collapsed)
                                .into_any_element()
                        })
                        .when(expandable || expanded, |this| {
                            let label = t(if expanded {
                                "space.descriptionShowLess"
                            } else {
                                "space.descriptionShowMore"
                            });
                            this.child(
                                div().flex().child(
                                    Button::new("space-description-toggle")
                                        .link()
                                        .xsmall()
                                        .label(label.clone())
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.description_expanded = !this.description_expanded;
                                            cx.notify();
                                        }))
                                        .test_text(label),
                                ),
                            )
                        }),
                )
            })
            .child(
                div()
                    .flex_none()
                    .w_full()
                    .px(r(10.))
                    .pt(r(10.))
                    .pb(r(6.))
                    .child(
                        Input::new(&self.filter)
                            .small()
                            .prefix(Icon::new(IconName::Search).small())
                            .cleanable(true),
                    ),
            )
            .when_some(status, |this, text| {
                this.child(
                    div()
                        .id("room-list-status")
                        .px(r(14.))
                        .pb_1()
                        .text_xs()
                        .text_color(muted)
                        .child(text.clone())
                        .test_text(text),
                )
            })
            .child(
                div()
                    .id("sidebar-list-region")
                    .key_context("RoomList")
                    .track_focus(&self.focus)
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .child(
                        v_virtual_list(cx.entity(), "sidebar-list", sizes, |this, range, _, cx| {
                            let frame = this.frame.clone();
                            range
                                .filter(|at| *at < frame.rows.len())
                                .map(|at| this.row_element(&frame, at, cx))
                                .collect::<Vec<_>>()
                        })
                        .track_scroll(&self.scroll)
                        .pb_2(),
                    )
                    .vertical_scrollbar(&self.scroll),
            )
            .children(self.status_line(&state, cx))
    }
}

impl Sidebar {
    /// Signs out through Core; the confirmation lives in `settings`.
    pub fn sign_out(store: &Entity<Store>, cx: &mut App) -> RequestId {
        store.update(cx, |store, _| {
            let request = store
                .bridge()
                .send(|request_id| CoreCommand::Account(AccountCommand::Logout { request_id }));
            store.watch(request, "sign out");
            request
        })
    }
}

#[cfg(test)]
mod sync_text_tests {
    use core::prelude::v1::test;

    use super::*;

    #[test]
    fn a_named_reason_is_shown_and_any_other_text_is_left_out() {
        for (reason, id) in [
            ("network_offline", "sync.reasonNetworkOffline"),
            (SYNC_REASON_STALLED, "sync.reasonStalled"),
            ("sync_failed_auth", "sync.reasonAuth"),
            ("sync_failed_store", "sync.reasonStore"),
        ] {
            let text = sync_text("sync.failed", "sync.failedWithReason", reason);
            assert_eq!(
                text,
                tf("sync.failedWithReason", &[("reason", &t(id))]),
                "{reason}"
            );
        }
        let plain = t("sync.reconnecting");
        for reason in ["", "Connection refused by https://example.invalid"] {
            let text = sync_text("sync.reconnecting", "sync.reconnectingWithReason", reason);
            assert_eq!(text, plain);
            assert!(!text.contains("example.invalid"));
        }
    }
}
