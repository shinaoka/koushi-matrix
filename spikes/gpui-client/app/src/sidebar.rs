//! Rooms, people and invitations.
//!
//! Sections, row bounds and counts come from Core's `SidebarModel`; this view
//! only lays them out and dispatches the commands the shipping client uses.

use std::collections::HashSet;

use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    component::{
        ActiveTheme as _, Icon, IconName, Sizable as _, WindowExt as _,
        avatar::Avatar,
        button::{Button, ButtonVariant, ButtonVariants as _},
        h_flex,
        menu::{ContextMenuExt as _, DropdownMenu as _, PopupMenu, PopupMenuItem},
        spinner::Spinner,
        v_flex,
    },
    *,
};
use koushi_gpui_bridge::{
    protocol::{
        AccountCommand, AppCommand, CoreCommand, EventNavigationMissingTargetPolicy, RequestId,
        RoomCommand, SyncCommand,
    },
    state::{
        AppState, EventNavigationSource, RoomListItem, RoomNotificationMode, RoomTagKind,
        SIDEBAR_HOME_SCOPE_KEY, SessionState, SettingsPatch, SidebarModel, SidebarSectionBound,
        SidebarSectionKind, SidebarSectionPatch, SyncState, compose_sidebar_for_state,
    },
};

use crate::{
    room_dialogs,
    search::{SearchDialog, SearchEvent},
    settings,
    store::Store,
};

/// `OpenSearch` and `OpenSettings` are never emitted: the sidebar opens both
/// dialogs itself and routes their results.
pub enum SidebarEvent {
    OpenRoom(String),
    OpenSearch,
    OpenSettings,
}

/// Submits a command and reports its failure as "Could not {action}".
pub fn dispatch(
    store: &Entity<Store>,
    cx: &mut App,
    action: &'static str,
    build: impl FnOnce(RequestId) -> CoreCommand,
) {
    store.update(cx, |store, _| {
        let request = store.bridge().send(build);
        store.watch(request, action);
    });
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Section {
    Invitations,
    Favourites,
    Rooms,
    People,
    LowPriority,
}

impl Section {
    fn id(self) -> &'static str {
        match self {
            Self::Invitations => "invitations",
            Self::Favourites => "favourites",
            Self::Rooms => "rooms",
            Self::People => "people",
            Self::LowPriority => "low-priority",
        }
    }

    fn title(self) -> &'static str {
        match self {
            Self::Invitations => "Invitations",
            Self::Favourites => "Favourites",
            Self::Rooms => "Rooms",
            Self::People => "People",
            Self::LowPriority => "Low priority",
        }
    }

    /// The sections whose collapse and row bound Core persists.
    fn core_kind(self) -> Option<SidebarSectionKind> {
        match self {
            Self::Rooms => Some(SidebarSectionKind::Rooms),
            Self::People => Some(SidebarSectionKind::Dms),
            Self::LowPriority => Some(SidebarSectionKind::LowPriority),
            _ => None,
        }
    }
}

pub struct Sidebar {
    store: Entity<Store>,
    /// Favourites and invitations have no persisted collapse in Core.
    collapsed_locally: HashSet<&'static str>,
    search_subscription: Option<Subscription>,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<SidebarEvent> for Sidebar {}

impl Sidebar {
    pub fn new(store: Entity<Store>, _: &mut Window, cx: &mut Context<Self>) -> Self {
        let observe = cx.observe(&store, |_, _, cx| cx.notify());
        let this = cx.weak_entity();
        // Interceptors run before text inputs see the key, so the shortcuts
        // also work while the composer has focus.
        let keys = cx.intercept_keystrokes(move |event, window, cx| {
            let key = &event.keystroke;
            let m = key.modifiers;
            let search = m.platform && !m.alt && !m.shift && !m.control && key.key == "k";
            let step = match key.key.as_str() {
                "up" if m.alt && !m.platform && !m.shift => Some(-1),
                "down" if m.alt && !m.platform && !m.shift => Some(1),
                _ => None,
            };
            if !search && step.is_none() || window.has_active_dialog(cx) {
                return;
            }
            let _ = this.update(cx, |this, cx| {
                if !matches!(this.store.read(cx).state().session, SessionState::Ready(_)) {
                    return;
                }
                if search {
                    this.open_search(window, cx);
                } else if let Some(step) = step {
                    this.step_room(step, cx);
                }
                cx.stop_propagation();
            });
        });
        Self {
            store,
            collapsed_locally: HashSet::new(),
            search_subscription: None,
            _subscriptions: vec![observe, keys],
        }
    }

    pub fn open_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let dialog = SearchDialog::open(self.store.clone(), window, cx);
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

    /// Moves to the previous or next room in the order the sidebar shows.
    fn step_room(&mut self, step: isize, cx: &mut Context<Self>) {
        let state = self.store.read(cx).state().clone();
        let model = compose_sidebar_for_state(&state);
        let order: Vec<&str> = self
            .visible_rows(&model, Section::Favourites)
            .into_iter()
            .chain(self.visible_rows(&model, Section::Rooms))
            .chain(self.visible_rows(&model, Section::People))
            .chain(self.visible_rows(&model, Section::LowPriority))
            .map(|row| row.room_id.as_str())
            .collect();
        if order.is_empty() {
            return;
        }
        let current = state
            .navigation
            .active_room_id
            .as_deref()
            .and_then(|id| order.iter().position(|room| *room == id));
        let next = match current {
            Some(at) => (at as isize + step).rem_euclid(order.len() as isize) as usize,
            None if step > 0 => 0,
            None => order.len() - 1,
        };
        cx.emit(SidebarEvent::OpenRoom(order[next].to_owned()));
    }

    fn is_collapsed(&self, model: &SidebarModel, section: Section) -> bool {
        match section {
            Section::Rooms => model.rooms_collapsed,
            Section::People => model.dms_collapsed,
            Section::LowPriority => model.low_priority_collapsed,
            other => self.collapsed_locally.contains(other.id()),
        }
    }

    fn bound(model: &SidebarModel, section: Section) -> Option<SidebarSectionBound> {
        match section {
            Section::Rooms => model.section_bounds.rooms,
            Section::People => model.section_bounds.dms,
            Section::LowPriority => model.section_bounds.low_priority,
            _ => None,
        }
    }

    /// The rows the section shows: Core's bound, then the pinned open room.
    /// Favourites are listed on their own, so Rooms leaves them out.
    fn visible_rows<'a>(&self, model: &'a SidebarModel, section: Section) -> Vec<&'a RoomListItem> {
        if self.is_collapsed(model, section) {
            return Vec::new();
        }
        let items: &[RoomListItem] = match section {
            Section::Favourites => &model.sections.favourites,
            Section::Rooms => &model.sections.rooms,
            Section::People => &model.sections.people,
            Section::LowPriority => &model.sections.low_priority,
            Section::Invitations => return Vec::new(),
        };
        let mut rows: Vec<&RoomListItem> = match Self::bound(model, section) {
            Some(bound) => items
                .iter()
                .take(bound.visible_count)
                .chain(bound.pinned_row_index.and_then(|index| items.get(index)))
                .collect(),
            None => items.iter().collect(),
        };
        if section == Section::Rooms {
            rows.retain(|row| row.tags.favourite.is_none());
        }
        rows
    }

    fn toggle_section(&mut self, section: Section, model: &SidebarModel, cx: &mut Context<Self>) {
        match section.core_kind() {
            Some(kind) => {
                let collapsed = !self.is_collapsed(model, section);
                self.patch_section(kind, model, cx, |patch| patch.collapsed = Some(collapsed));
            }
            None => {
                if !self.collapsed_locally.remove(section.id()) {
                    self.collapsed_locally.insert(section.id());
                }
                cx.notify();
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

    fn header(&self, state: &AppState, cx: &mut Context<Self>) -> impl IntoElement {
        let name = account_name(state);
        let store = self.store.clone();
        let add_store = self.store.clone();
        h_flex()
            .h(px(48.))
            .flex_none()
            .w_full()
            .px_2()
            .gap_1()
            .items_center()
            .child(
                div().flex_1().min_w_0().child(
                    Button::new("account-menu")
                        .ghost()
                        .w_full()
                        .justify_start()
                        .child(Avatar::new().name(name.clone()).with_size(px(24.)))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .text_left()
                                .font_weight(FontWeight::SEMIBOLD)
                                .child(name),
                        )
                        .dropdown_menu(move |menu, _, _| {
                            let settings_store = store.clone();
                            let sign_out_store = store.clone();
                            menu.item(PopupMenuItem::new("Settings").on_click(
                                move |_, window, cx| {
                                    settings::SettingsDialog::open(
                                        settings_store.clone(),
                                        window,
                                        cx,
                                    );
                                },
                            ))
                            .separator()
                            .item(
                                PopupMenuItem::new("Sign out").on_click(move |_, window, cx| {
                                    settings::confirm_sign_out(sign_out_store.clone(), window, cx);
                                }),
                            )
                        }),
                ),
            )
            .child(
                Button::new("search")
                    .ghost()
                    .small()
                    .icon(IconName::Search)
                    .tooltip("Search")
                    .on_click(cx.listener(|this, _, window, cx| this.open_search(window, cx))),
            )
            .child(
                Button::new("add")
                    .ghost()
                    .small()
                    .icon(IconName::Plus)
                    .tooltip("Add")
                    .dropdown_menu(move |menu, _, _| {
                        let (a, b, c) = (add_store.clone(), add_store.clone(), add_store.clone());
                        menu.item(
                            PopupMenuItem::new("New room").on_click(move |_, window, cx| {
                                room_dialogs::open_create_room(a.clone(), window, cx)
                            }),
                        )
                        .item(PopupMenuItem::new("New direct message").on_click(
                            move |_, window, cx| room_dialogs::open_start_dm(b.clone(), window, cx),
                        ))
                        .item(
                            PopupMenuItem::new("Join room").on_click(move |_, window, cx| {
                                room_dialogs::open_join_room(c.clone(), window, cx)
                            }),
                        )
                    }),
            )
    }

    fn space_switcher(&self, model: &SidebarModel, cx: &mut Context<Self>) -> impl IntoElement {
        let border = cx.theme().border;
        let primary = cx.theme().primary;
        let store = self.store.clone();
        let select = move |space_id: Option<String>, cx: &mut App| {
            dispatch(&store, cx, "switch the space", |request_id| {
                CoreCommand::Room(RoomCommand::SelectSpace {
                    request_id,
                    space_id,
                })
            });
        };
        let home = {
            let select = select.clone();
            let active = model.account_home.is_active;
            let attention = model.account_home.attention_count;
            div()
                .id("space-home")
                .test_support()
                .role(Role::Button)
                .aria_label("Home")
                .relative()
                .h(px(28.))
                .px_2()
                .flex()
                .items_center()
                .rounded_md()
                .text_sm()
                .border_1()
                .border_color(if active { primary } else { border })
                .when(active, |this| this.font_weight(FontWeight::SEMIBOLD))
                .hover(|this| this.bg(cx.theme().list_hover))
                .cursor_pointer()
                .child("Home")
                .when(attention > 0, |this| this.child(attention_dot(cx)))
                .on_click(move |_, _, cx| select(None, cx))
        };
        h_flex()
            .flex_none()
            .w_full()
            .flex_wrap()
            .gap_1()
            .px_2()
            .pb_2()
            .child(home)
            .children(model.space_rail.iter().map(|space| {
                let id = space.space_id.clone();
                let select = select.clone();
                let tooltip: SharedString = space.display_name.clone().into();
                div()
                    .id(SharedString::from(format!("space-{id}")))
                    .test_support()
                    .role(Role::Button)
                    .aria_label(tooltip.clone())
                    .relative()
                    .size(px(28.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded_md()
                    .border_1()
                    .border_color(if space.is_active { primary } else { border })
                    .hover(|this| this.bg(cx.theme().list_hover))
                    .cursor_pointer()
                    .tooltip(move |window, cx| {
                        gpui_kit::component::tooltip::Tooltip::new(tooltip.clone())
                            .build(window, cx)
                    })
                    .child(
                        Avatar::new()
                            .name(space.display_name.clone())
                            .with_size(px(20.)),
                    )
                    .when(space.unread_count > 0, |this| this.child(attention_dot(cx)))
                    .on_click(move |_, _, cx| select(Some(id.clone()), cx))
            }))
    }

    fn section_header(
        &self,
        section: Section,
        model: &SidebarModel,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let collapsed = self.is_collapsed(model, section);
        // A collapsed section keeps Core's unread count on its header.
        let (unread, highlight) = match section {
            Section::Rooms => (model.space_unread_count, model.space_highlight_count),
            Section::People => (model.dm_unread_count, model.dm_highlight_count),
            _ => (0, 0),
        };
        let model_for_click = model.clone();
        h_flex()
            .id(SharedString::from(format!("section-{}", section.id())))
            .test_support()
            .role(Role::Button)
            .aria_label(section.title())
            .h(px(26.))
            .flex_none()
            .w_full()
            .px_3()
            .mt_1()
            .gap_1()
            .items_center()
            .text_xs()
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(cx.theme().muted_foreground)
            .cursor_pointer()
            .hover(|this| this.text_color(cx.theme().foreground))
            .child(
                Icon::new(if collapsed {
                    IconName::ChevronRight
                } else {
                    IconName::ChevronDown
                })
                .size_3(),
            )
            .child(div().flex_1().min_w_0().truncate().child(section.title()))
            .when(collapsed && unread > 0, |this| {
                this.child(count_pill(unread, highlight > 0, false, cx))
            })
            .on_click(
                cx.listener(move |this, _, _, cx| {
                    this.toggle_section(section, &model_for_click, cx)
                }),
            )
    }

    fn show_more(
        &self,
        section: Section,
        bound: SidebarSectionBound,
        model: &SidebarModel,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let kind = section.core_kind();
        let model = model.clone();
        let label = if bound.expanded {
            "Show less".to_owned()
        } else {
            format!("Show {} more", bound.hidden_count)
        };
        h_flex()
            .id(SharedString::from(format!("more-{}", section.id())))
            .test_support()
            .role(Role::Button)
            .aria_label(label.clone())
            .h(px(24.))
            .flex_none()
            .mx_1()
            .px_3()
            .items_center()
            .rounded_md()
            .text_xs()
            .text_color(cx.theme().muted_foreground)
            .cursor_pointer()
            .hover(|this| this.bg(cx.theme().list_hover))
            .child(label)
            .on_click(cx.listener(move |this, _, _, cx| {
                if let Some(kind) = kind {
                    let expanded = !bound.expanded;
                    this.patch_section(kind, &model, cx, |patch| patch.expanded = Some(expanded));
                }
            }))
    }

    fn invite_row(
        &self,
        invite: &koushi_gpui_bridge::state::InvitePreview,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let (accept, decline) = (invite.room_id.clone(), invite.room_id.clone());
        let (accept_store, decline_store) = (self.store.clone(), self.store.clone());
        h_flex()
            .id(SharedString::from(format!("invite-{}", invite.room_id)))
            .test_support()
            .aria_label(format!("Invitation to {}", invite.display_name))
            .text_sm()
            .h(px(36.))
            .flex_none()
            .mx_1()
            .pl_2()
            .pr_1()
            .gap_2()
            .items_center()
            .rounded_md()
            .child(
                Avatar::new()
                    .name(invite.display_name.clone())
                    .with_size(px(24.)),
            )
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
                    .when_some(invite.inviter_display_name.clone(), |this, inviter| {
                        this.child(
                            div()
                                .truncate()
                                .text_xs()
                                .text_color(cx.theme().muted_foreground)
                                .child(format!("from {inviter}")),
                        )
                    }),
            )
            .child(
                Button::new(SharedString::from(format!("accept-{accept}")))
                    .ghost()
                    .xsmall()
                    .icon(IconName::Check)
                    .tooltip("Accept")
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
                    .tooltip("Decline")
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

    fn room_row(
        &self,
        section: Section,
        room: &RoomListItem,
        state: &AppState,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let selected = state.navigation.active_room_id.as_deref() == Some(room.room_id.as_str());
        let unread = !room.is_muted && (room.display_count > 0 || room.has_unread_content);
        let mention = room.has_unread_mention || room.highlight_count > 0;
        let id = room.room_id.clone();
        let (fg, muted_fg) = (cx.theme().foreground, cx.theme().muted_foreground);
        let info = RoomMenu {
            room_id: room.room_id.clone(),
            name: room.display_name.clone(),
            unread: room.display_count > 0 || room.has_unread_content,
            favourite: room.tags.favourite.is_some(),
            low_priority: room.tags.low_priority.is_some(),
            mode: state
                .room_notification_settings
                .get(&room.room_id)
                .map(|settings| settings.mode)
                .unwrap_or_default(),
        };
        let store = self.store.clone();
        h_flex()
            .id(SharedString::from(format!(
                "room-{}-{}",
                section.id(),
                room.room_id
            )))
            .test_support()
            .role(Role::Button)
            .aria_label(room.display_name.clone())
            .aria_selected(selected)
            .h(px(32.))
            .flex_none()
            .mx_1()
            .pl_2()
            .pr_2()
            .gap_2()
            .items_center()
            .rounded_md()
            .cursor_pointer()
            .text_sm()
            .text_color(if room.is_muted { muted_fg } else { fg })
            .when(selected, |this| this.bg(cx.theme().accent))
            .when(!selected, |this| {
                this.hover(|this| this.bg(cx.theme().list_hover))
            })
            .child(
                Avatar::new()
                    .name(room.display_name.clone())
                    .with_size(px(22.)),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .when(unread, |this| this.font_weight(FontWeight::BOLD))
                    .child(room.display_name.clone()),
            )
            .when(room.display_count > 0, |this| {
                this.child(count_pill(room.display_count, mention, room.is_muted, cx))
            })
            .when(room.display_count == 0 && unread, |this| {
                this.child(
                    div()
                        .flex_none()
                        .size(px(8.))
                        .rounded_full()
                        .bg(if mention {
                            cx.theme().danger
                        } else {
                            cx.theme().primary
                        }),
                )
            })
            .on_click(cx.listener(move |_, _, _, cx| cx.emit(SidebarEvent::OpenRoom(id.clone()))))
            .context_menu(move |menu, window, cx| room_menu(menu, window, cx, &store, &info))
    }

    fn status_line(&self, state: &AppState, cx: &mut Context<Self>) -> Option<impl IntoElement> {
        let (text, retry) = match &state.sync {
            SyncState::Running => return None,
            SyncState::Starting => ("Connecting…", false),
            SyncState::Reconnecting { .. } => ("Reconnecting…", false),
            SyncState::Failed { .. } => ("Connection lost", true),
            SyncState::Stopped => ("Not connected", true),
        };
        Some(
            h_flex()
                .id("sync-status")
                .flex_none()
                .w_full()
                .min_h(px(36.))
                .px_3()
                .py_1()
                .gap_2()
                .items_center()
                .border_t_1()
                .border_color(cx.theme().border)
                .text_xs()
                .text_color(cx.theme().muted_foreground)
                .when(!retry, |this| this.child(Spinner::new().small()))
                .child(div().flex_1().min_w_0().truncate().child(text))
                .when(retry, |this| {
                    this.child(Button::new("sync-retry").small().label("Retry").on_click(
                        cx.listener(|this, _, _, cx| {
                            dispatch(&this.store, cx, "reconnect", |request_id| {
                                CoreCommand::Sync(SyncCommand::Restart { request_id })
                            });
                        }),
                    ))
                }),
        )
    }
}

struct RoomMenu {
    room_id: String,
    name: String,
    unread: bool,
    favourite: bool,
    low_priority: bool,
    mode: RoomNotificationMode,
}

fn room_menu(
    menu: PopupMenu,
    window: &mut Window,
    cx: &mut Context<PopupMenu>,
    store: &Entity<Store>,
    info: &RoomMenu,
) -> PopupMenu {
    let read = {
        let (store, room_id, unread) = (store.clone(), info.room_id.clone(), info.unread);
        PopupMenuItem::new(if unread {
            "Mark as read"
        } else {
            "Mark as unread"
        })
        .on_click(move |_, _, cx| {
            let room_id = room_id.clone();
            dispatch(&store, cx, "update the room", |request_id| {
                CoreCommand::Room(if unread {
                    RoomCommand::MarkRoomAndThreadsAsRead {
                        request_id,
                        room_id,
                    }
                } else {
                    RoomCommand::MarkRoomAsUnread {
                        request_id,
                        room_id,
                        unread: true,
                    }
                })
            });
        })
    };
    let tag_item = |label: &'static str, tag: RoomTagKind, on: bool| {
        let (store, room_id) = (store.clone(), info.room_id.clone());
        PopupMenuItem::new(label)
            .checked(on)
            .on_click(move |_, _, cx| {
                let room_id = room_id.clone();
                dispatch(&store, cx, "update the room", |request_id| {
                    CoreCommand::Room(if on {
                        RoomCommand::RemoveTag {
                            request_id,
                            room_id,
                            tag,
                        }
                    } else {
                        RoomCommand::SetTag {
                            request_id,
                            room_id,
                            tag,
                            order: None,
                        }
                    })
                });
            })
    };
    let (notify_store, notify_room, mode) = (store.clone(), info.room_id.clone(), info.mode);
    let (leave_store, leave_room, leave_name) =
        (store.clone(), info.room_id.clone(), info.name.clone());
    menu.item(read)
        .item(tag_item(
            "Favourite",
            RoomTagKind::Favourite,
            info.favourite,
        ))
        .item(tag_item(
            "Low priority",
            RoomTagKind::LowPriority,
            info.low_priority,
        ))
        .separator()
        .submenu("Notifications", window, cx, move |menu, _, _| {
            [
                ("All messages", RoomNotificationMode::All),
                ("Mentions only", RoomNotificationMode::Mentions),
                ("Muted", RoomNotificationMode::Mute),
            ]
            .into_iter()
            .fold(menu, |menu, (label, choice)| {
                let (store, room_id) = (notify_store.clone(), notify_room.clone());
                menu.item(PopupMenuItem::new(label).checked(mode == choice).on_click(
                    move |_, _, cx| {
                        let room_id = room_id.clone();
                        dispatch(&store, cx, "change notifications", |request_id| {
                            CoreCommand::Room(RoomCommand::SetRoomNotificationMode {
                                request_id,
                                room_id,
                                mode: choice,
                            })
                        });
                    },
                ))
            })
        })
        .separator()
        .item(
            PopupMenuItem::new("Leave room…")
                .danger()
                .on_click(move |_, window, cx| {
                    confirm_leave(
                        leave_store.clone(),
                        leave_room.clone(),
                        leave_name.clone(),
                        window,
                        cx,
                    )
                }),
        )
}

/// Asks before leaving, since a private room cannot be rejoined without an
/// invitation.
pub fn confirm_leave(
    store: Entity<Store>,
    room_id: String,
    name: String,
    window: &mut Window,
    cx: &mut App,
) {
    window.open_alert_dialog(cx, move |dialog, _, _| {
        let (store, room_id) = (store.clone(), room_id.clone());
        dialog
            .title(format!("Leave “{name}”?"))
            .description("You may need an invitation to join again.")
            .ok_text("Leave")
            .ok_variant(ButtonVariant::Danger)
            .show_cancel(true)
            .on_ok(move |_, _, cx| {
                let room_id = room_id.clone();
                dispatch(&store, cx, "leave the room", |request_id| {
                    CoreCommand::Room(RoomCommand::LeaveRoom {
                        request_id,
                        room_id,
                    })
                });
                true
            })
    });
}

fn account_name(state: &AppState) -> String {
    if let Some(name) = state
        .profile
        .own
        .display_name
        .as_deref()
        .filter(|name| !name.is_empty())
    {
        return name.to_owned();
    }
    match &state.session {
        SessionState::Ready(info) | SessionState::Locked(info) => info
            .user_id
            .trim_start_matches('@')
            .split(':')
            .next()
            .unwrap_or_default()
            .to_owned(),
        _ => String::new(),
    }
}

fn count_pill(count: u64, mention: bool, muted: bool, cx: &App) -> impl IntoElement {
    let theme = cx.theme();
    let (bg, fg) = if mention {
        (theme.danger, theme.danger_foreground)
    } else if muted {
        (theme.muted, theme.muted_foreground)
    } else {
        (theme.primary, theme.primary_foreground)
    };
    div()
        .flex_none()
        .h(px(18.))
        .min_w(px(18.))
        .px_1()
        .flex()
        .items_center()
        .justify_center()
        .rounded_full()
        .bg(bg)
        .text_color(fg)
        .text_xs()
        .font_weight(FontWeight::SEMIBOLD)
        .child(if count > 99 {
            "99+".to_owned()
        } else {
            count.to_string()
        })
}

fn attention_dot(cx: &App) -> impl IntoElement {
    div()
        .absolute()
        .top(px(-2.))
        .right(px(-2.))
        .size(px(8.))
        .rounded_full()
        .bg(cx.theme().danger)
}

impl Render for Sidebar {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let state = self.store.read(cx).state().clone();
        let model = compose_sidebar_for_state(&state);

        let mut body = v_flex().w_full().pb_2();
        if !state.invites.is_empty() {
            body = body.child(self.section_header(Section::Invitations, &model, cx));
            if !self.is_collapsed(&model, Section::Invitations) {
                for invite in &state.invites {
                    body = body.child(self.invite_row(invite, cx));
                }
            }
        }
        for section in [
            Section::Favourites,
            Section::Rooms,
            Section::People,
            Section::LowPriority,
        ] {
            let total = match section {
                Section::Favourites => model.sections.favourites.len(),
                Section::Rooms => model
                    .sections
                    .rooms
                    .iter()
                    .filter(|room| room.tags.favourite.is_none())
                    .count(),
                Section::People => model.sections.people.len(),
                _ => model.sections.low_priority.len(),
            };
            if total == 0 {
                continue;
            }
            body = body.child(self.section_header(section, &model, cx));
            for row in self.visible_rows(&model, section) {
                body = body.child(self.room_row(section, row, &state, cx));
            }
            if !self.is_collapsed(&model, section)
                && let Some(bound) = Self::bound(&model, section)
                && bound.shows_expand_control
            {
                body = body.child(self.show_more(section, bound, &model, cx));
            }
        }

        v_flex()
            .size_full()
            .min_w_0()
            .overflow_hidden()
            .child(self.header(&state, cx))
            .when(!model.space_rail.is_empty(), |this| {
                this.child(self.space_switcher(&model, cx))
            })
            .child(
                div()
                    .id("sidebar-scroll")
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .overflow_y_scroll()
                    .child(body),
            )
            .children(self.status_line(&state, cx))
    }
}

impl Sidebar {
    /// Signs out through Core; the confirmation lives in `settings`.
    pub fn sign_out(store: &Entity<Store>, cx: &mut App) {
        dispatch(store, cx, "sign out", |request_id| {
            CoreCommand::Account(AccountCommand::Logout { request_id })
        });
    }
}
