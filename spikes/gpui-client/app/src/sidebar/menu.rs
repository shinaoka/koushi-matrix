//! The menu of one room in the list, and the confirmations behind it.

use gpui_kit::{
    component::{
        WindowExt as _,
        button::ButtonVariant,
        menu::{PopupMenu, PopupMenuItem},
    },
    *,
};
use koushi_gpui_bridge::{
    protocol::{CoreCommand, RoomCommand},
    state::{RoomNotificationMode, RoomTagKind},
};

use super::dispatch;
use crate::{
    i18n::{t, tf},
    panels::{self, Panel},
    store::Store,
};

/// What the menu needs to know about the room, taken when it is built.
pub struct RoomMenu {
    pub room_id: String,
    pub name: String,
    pub dm: bool,
    /// The other person of a direct chat with one person.
    pub person: Option<String>,
    /// Unread in the main timeline, and the event a read marker can go to.
    pub main_unread: bool,
    pub latest_event_id: Option<String>,
    /// Anything unread, in threads too.
    pub any_unread: bool,
    pub favourite: bool,
    pub low_priority: bool,
    pub mode: RoomNotificationMode,
    pub this: WeakEntity<super::Sidebar>,
}

/// `https://matrix.to` link of a room, with its server as the route.
pub fn room_link(room_id: &str) -> String {
    match room_id.split_once(':') {
        Some((_, server)) if !server.is_empty() => {
            format!("https://matrix.to/#/{room_id}?via={server}")
        }
        _ => format!("https://matrix.to/#/{room_id}"),
    }
}

pub fn room_menu(
    menu: PopupMenu,
    window: &mut Window,
    cx: &mut Context<PopupMenu>,
    store: &Entity<Store>,
    info: &RoomMenu,
) -> PopupMenu {
    let mut menu = menu;
    {
        let (this, room_id) = (info.this.clone(), info.room_id.clone());
        menu = menu.item(
            PopupMenuItem::new(t("context.selectRoom")).on_click(move |_, _, cx| {
                let _ = this.update(cx, |_, cx| {
                    cx.emit(super::SidebarEvent::OpenRoom(room_id.clone()))
                });
            }),
        );
    }
    {
        let room_id = info.room_id.clone();
        menu = menu.item(PopupMenuItem::new(t("context.openRoomInfo")).on_click(
            move |_, _, cx| {
                panels::open(
                    Panel::RoomInfo {
                        room_id: room_id.clone(),
                    },
                    cx,
                );
            },
        ));
    }
    if let Some(user_id) = info.person.clone() {
        let room_id = info.room_id.clone();
        menu = menu.item(PopupMenuItem::new(t("context.openUserInfo")).on_click(
            move |_, _, cx| {
                panels::open(
                    Panel::Member {
                        room_id: room_id.clone(),
                        user_id: user_id.clone(),
                    },
                    cx,
                );
            },
        ));
    }
    {
        let (this, room_id) = (info.this.clone(), info.room_id.clone());
        menu = menu.item(PopupMenuItem::new(t("context.searchInRoom")).on_click(
            move |_, window, cx| {
                let room_id = room_id.clone();
                let _ = this.update(cx, |sidebar, cx| {
                    sidebar.open_search_in_room(room_id, window, cx)
                });
            },
        ));
    }
    menu = menu.separator();
    if let Some(event_id) = info.latest_event_id.clone().filter(|_| info.main_unread) {
        let (store, room_id) = (store.clone(), info.room_id.clone());
        menu = menu.item(
            PopupMenuItem::new(t("room.markAsRead")).on_click(move |_, _, cx| {
                let (room_id, event_id) = (room_id.clone(), event_id.clone());
                dispatch(&store, cx, "mark the room as read", |request_id| {
                    CoreCommand::Room(RoomCommand::MarkRoomAsRead {
                        request_id,
                        room_id,
                        event_id,
                    })
                });
            }),
        );
    }
    if info.any_unread {
        let (store, room_id) = (store.clone(), info.room_id.clone());
        menu = menu.item(
            PopupMenuItem::new(t("room.markAllAsRead")).on_click(move |_, _, cx| {
                let room_id = room_id.clone();
                dispatch(&store, cx, "mark the room as read", |request_id| {
                    CoreCommand::Room(RoomCommand::MarkRoomAndThreadsAsRead {
                        request_id,
                        room_id,
                    })
                });
            }),
        );
    }
    {
        let (store, room_id) = (store.clone(), info.room_id.clone());
        menu = menu.item(
            PopupMenuItem::new(t("room.markAsUnread")).on_click(move |_, _, cx| {
                let room_id = room_id.clone();
                dispatch(&store, cx, "mark the room as unread", |request_id| {
                    CoreCommand::Room(RoomCommand::MarkRoomAsUnread {
                        request_id,
                        room_id,
                        unread: true,
                    })
                });
            }),
        );
    }
    let tag_item = |label: SharedString, tag: RoomTagKind, on: bool| {
        let (store, room_id) = (store.clone(), info.room_id.clone());
        PopupMenuItem::new(label).on_click(move |_, _, cx| {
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
    menu = menu
        .separator()
        .item(tag_item(
            t(if info.favourite {
                "context.removeFromFavourites"
            } else {
                "context.addToFavourites"
            }),
            RoomTagKind::Favourite,
            info.favourite,
        ))
        .item(tag_item(
            t(if info.low_priority {
                "context.removeFromLowPriority"
            } else {
                "context.addToLowPriority"
            }),
            RoomTagKind::LowPriority,
            info.low_priority,
        ));
    let (notify_store, notify_room, mode) = (store.clone(), info.room_id.clone(), info.mode);
    menu = menu.submenu(t("room.notifications"), window, cx, move |menu, _, _| {
        [
            ("room.notifyModeAll", RoomNotificationMode::All),
            ("room.notifyModeMentions", RoomNotificationMode::Mentions),
            ("room.notifyModeMute", RoomNotificationMode::Mute),
        ]
        .into_iter()
        .fold(menu, |menu, (label, choice)| {
            let (store, room_id) = (notify_store.clone(), notify_room.clone());
            menu.item(
                PopupMenuItem::new(t(label))
                    .checked(mode == choice)
                    .on_click(move |_, _, cx| {
                        let room_id = room_id.clone();
                        dispatch(&store, cx, "change notifications", |request_id| {
                            CoreCommand::Room(RoomCommand::SetRoomNotificationMode {
                                request_id,
                                room_id,
                                mode: choice,
                            })
                        });
                    }),
            )
        })
    });
    {
        let room_id = info.room_id.clone();
        menu = menu.separator().item(
            // No catalogue id for copying a link.
            PopupMenuItem::new(t("room.copyShareLink")).on_click(move |_, _, cx| {
                cx.write_to_clipboard(ClipboardItem::new_string(room_link(&room_id)));
            }),
        );
    }
    {
        let room_id = info.room_id.clone();
        menu = menu.item(
            PopupMenuItem::new(t("room.invitePeople")).on_click(move |_, _, cx| {
                panels::open(
                    Panel::Invite {
                        room_id: room_id.clone(),
                    },
                    cx,
                );
            }),
        );
    }
    let (leave_store, leave_room, leave_name, dm) = (
        store.clone(),
        info.room_id.clone(),
        info.name.clone(),
        info.dm,
    );
    let (report_store, report_id) = (store.clone(), info.room_id.clone());
    menu.separator()
        .item(
            PopupMenuItem::new(t("context.reportRoom")).on_click(move |_, window, cx| {
                crate::room_manage::report_room(report_store.clone(), report_id.clone(), window, cx)
            }),
        )
        .item(
            PopupMenuItem::new(t(if info.dm {
                "context.leaveConversation"
            } else {
                "context.leaveRoom"
            }))
            .danger()
            .on_click(move |_, window, cx| {
                confirm_leave_room(
                    leave_store.clone(),
                    leave_room.clone(),
                    leave_name.clone(),
                    dm,
                    window,
                    cx,
                )
            }),
        )
}

/// Asks before leaving, since a private room cannot be rejoined without an
/// invitation.
pub fn confirm_leave_room(
    store: Entity<Store>,
    room_id: String,
    name: String,
    dm: bool,
    window: &mut Window,
    cx: &mut App,
) {
    window.open_alert_dialog(cx, move |dialog, _, _| {
        let (store, room_id) = (store.clone(), room_id.clone());
        let values = [("name", name.as_str())];
        let (title, copy, action) = if dm {
            (
                "room.leaveConfirmTitleDm",
                "room.leaveConfirmCopyDm",
                "room.leaveConfirmActionDm",
            )
        } else {
            (
                "room.leaveConfirmTitle",
                "room.leaveConfirmCopy",
                "room.leaveConfirmAction",
            )
        };
        dialog
            .title(tf(title, &values))
            .description(tf(copy, &values))
            .ok_text(t(action))
            .ok_variant(ButtonVariant::Danger)
            .show_cancel(true)
            .cancel_text(t("dialog.cancel"))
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

#[cfg(test)]
mod tests {
    use super::*;

    #[core::prelude::v1::test]
    fn link_routes_through_the_rooms_server() {
        assert_eq!(
            room_link("!abc:example.org"),
            "https://matrix.to/#/!abc:example.org?via=example.org"
        );
        assert_eq!(room_link("!abc"), "https://matrix.to/#/!abc");
    }
}
