//! Spaces: creating one, the rail with its menu, adding existing rooms,
//! leaving. The space's own rooms (joined, not joined, suggested) are the
//! sections of the room list while it is selected.

use std::rc::Rc;

use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    component::{
        ActiveTheme as _, Disableable as _, Sizable as _, VirtualListScrollHandle, WindowExt as _,
        button::{Button, ButtonVariant, ButtonVariants as _},
        h_flex,
        input::{Input, InputEvent, InputState},
        menu::{ContextMenuExt as _, PopupMenuItem},
        v_flex, v_virtual_list,
    },
    *,
};
use koushi_gpui_bridge::{
    protocol::{CoreCommand, RoomCommand},
    state::{
        SidebarModel, SpaceAddRoomStatus, SpaceRailItem, SuggestedRoomsOffer,
        compose_sidebar_for_state,
    },
};

use crate::{
    avatar,
    i18n::{t, tf, tn},
    panels::{self, Panel},
    sidebar::{Sidebar, attention_dot, dispatch},
    store::Store,
};

/// The rail order after moving `id` by `step`, or `None` at the ends.
pub fn moved_order(order: &[String], id: &str, step: isize) -> Option<Vec<String>> {
    let at = order.iter().position(|space| space == id)? as isize;
    let to = at + step;
    if to < 0 || to >= order.len() as isize {
        return None;
    }
    let mut out = order.to_vec();
    out.swap(at as usize, to as usize);
    Some(out)
}

/// Asks for a name and creates the space.
pub fn open_create(store: Entity<Store>, window: &mut Window, cx: &mut App) {
    let view = cx.new(|cx| CreateSpace::new(store, window, cx));
    window.open_dialog(cx, move |dialog, _, _| {
        dialog
            .title(t("dialog.createSpaceTitle"))
            .w(px(420.))
            .on_ok(|_, _, _| false)
            .child(view.clone())
    });
}

struct CreateSpace {
    store: Entity<Store>,
    name: Entity<InputState>,
    error: bool,
    focus_pending: bool,
    _subscriptions: Vec<Subscription>,
}

impl CreateSpace {
    fn new(store: Entity<Store>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let name =
            cx.new(|cx| InputState::new(window, cx).placeholder(t("room.namePlaceholderEmpty")));
        let typing = cx.subscribe_in(
            &name,
            window,
            |this, input, event, window, cx| match event {
                InputEvent::Change => {
                    this.error = false;
                    cx.notify();
                }
                InputEvent::PressEnter { .. }
                    if !input.update(cx, |input, _| input.is_composing()) =>
                {
                    this.submit(window, cx)
                }
                _ => {}
            },
        );
        Self {
            store,
            name,
            error: false,
            focus_pending: true,
            _subscriptions: vec![typing],
        }
    }

    fn submit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let name = self.name.read(cx).value().trim().to_owned();
        if name.is_empty() {
            self.error = true;
            cx.notify();
            return;
        }
        dispatch(&self.store, cx, "create the space", |request_id| {
            CoreCommand::Room(RoomCommand::CreateSpace { request_id, name })
        });
        window.close_dialog(cx);
    }
}

impl Render for CreateSpace {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if std::mem::take(&mut self.focus_pending) {
            self.name.update(cx, |input, cx| input.focus(window, cx));
        }
        v_flex()
            .gap_3()
            .child(Input::new(&self.name))
            .when(self.error, |this| {
                this.child(
                    div()
                        .text_xs()
                        .text_color(cx.theme().danger)
                        .child(t("dialog.roomAddressEmpty")),
                )
            })
            .child(
                h_flex().justify_end().child(
                    Button::new("create-space")
                        .primary()
                        .label(t("action.create"))
                        .on_click(cx.listener(|this, _, window, cx| this.submit(window, cx))),
                ),
            )
    }
}

/// Lists the joined rooms the selected space does not hold yet.
pub fn open_add_existing(
    store: Entity<Store>,
    space_id: String,
    window: &mut Window,
    cx: &mut App,
) {
    let current = store.read(cx).state().navigation.active_space_id.clone();
    if current.as_deref() != Some(space_id.as_str()) {
        let select = space_id.clone();
        dispatch(&store, cx, "switch the space", |request_id| {
            CoreCommand::Room(RoomCommand::SelectSpace {
                request_id,
                space_id: Some(select),
            })
        });
    }
    let view = cx.new(|cx| AddExisting::new(store, space_id, window, cx));
    window.open_dialog(cx, move |dialog, _, _| {
        dialog
            .w(px(460.))
            .on_ok(|_, _, _| false)
            .child(view.clone())
    });
}

struct AddExisting {
    store: Entity<Store>,
    space_id: String,
    search: Entity<InputState>,
    scroll: VirtualListScrollHandle,
    _subscriptions: Vec<Subscription>,
}

impl AddExisting {
    fn new(
        store: Entity<Store>,
        space_id: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let search =
            cx.new(|cx| InputState::new(window, cx).placeholder(t("spaceAddRooms.search")));
        let typing = cx.subscribe_in(&search, window, |_, _, event, _, cx| {
            if matches!(event, InputEvent::Change) {
                cx.notify();
            }
        });
        let observe = cx.observe(&store, |_, _, cx| cx.notify());
        Self {
            store,
            space_id,
            search,
            scroll: VirtualListScrollHandle::new(),
            _subscriptions: vec![typing, observe],
        }
    }

    /// The candidates of this space matching the search.
    fn rows(&self, cx: &App) -> Vec<koushi_gpui_bridge::state::SpaceAddRoomCandidate> {
        let needle = self.search.read(cx).value().trim().to_lowercase();
        let model = crate::sidebar::space_add_rooms(&self.store, cx);
        match model {
            Some(model) if model.space_id == self.space_id => model
                .candidates
                .into_iter()
                .filter(|c| needle.is_empty() || c.display_name.to_lowercase().contains(&needle))
                .collect(),
            _ => Vec::new(),
        }
    }
}

impl Render for AddExisting {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let rows = Rc::new(self.rows(cx));
        let name = self
            .store
            .read(cx)
            .state()
            .spaces
            .iter()
            .find(|space| space.space_id == self.space_id)
            .map(|space| space.display_name.clone())
            .unwrap_or_default();
        let rem = window.rem_size();
        let sizes = Rc::new(
            rows.iter()
                .map(|_| size(px(1.), rems(2.5).to_pixels(rem)))
                .collect::<Vec<_>>(),
        );
        let muted = cx.theme().muted_foreground;
        let empty = rows.is_empty();
        let list_rows = rows.clone();
        v_flex()
            .gap_2()
            .child(
                div()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(tf("spaceAddRooms.title", &[("spaceName", &name)])),
            )
            .child(
                div()
                    .text_xs()
                    .text_color(muted)
                    .child(t("spaceAddRooms.scope")),
            )
            .child(Input::new(&self.search))
            .child(if empty {
                let none = self.search.read(cx).value().trim().is_empty();
                div()
                    .text_sm()
                    .text_color(muted)
                    .child(t(if none {
                        "spaceAddRooms.empty"
                    } else {
                        "spaceAddRooms.noMatches"
                    }))
                    .into_any_element()
            } else {
                let store = self.store.clone();
                let space_id = self.space_id.clone();
                div()
                    .h(rems(16.0))
                    .w_full()
                    .child(
                        v_virtual_list(
                            cx.entity(),
                            "add-existing-list",
                            sizes,
                            move |_, range, _, cx| {
                                range
                                    .filter_map(|at| list_rows.get(at).cloned())
                                    .map(|room| {
                                        let (store, space_id, room_id) =
                                            (store.clone(), space_id.clone(), room.room_id.clone());
                                        let status = room.status;
                                        let busy = matches!(
                                            status,
                                            SpaceAddRoomStatus::Adding | SpaceAddRoomStatus::Added
                                        );
                                        h_flex()
                                            .h(rems(2.5))
                                            .w_full()
                                            .px_2()
                                            .gap_2()
                                            .items_center()
                                            .child(avatar::avatar(
                                                &store,
                                                room.avatar.as_ref(),
                                                &room.display_name,
                                                &room.room_id,
                                                22.,
                                                cx,
                                            ))
                                            .child(
                                                div()
                                                    .flex_1()
                                                    .min_w_0()
                                                    .truncate()
                                                    .child(room.display_name.clone()),
                                            )
                                            .child(
                                                Button::new(SharedString::from(format!(
                                                    "add-{room_id}"
                                                )))
                                                .xsmall()
                                                .label(t(match status {
                                                    SpaceAddRoomStatus::Adding => {
                                                        "spaceAddRooms.adding"
                                                    }
                                                    SpaceAddRoomStatus::Added => {
                                                        "spaceAddRooms.added"
                                                    }
                                                    SpaceAddRoomStatus::Failed { .. } => {
                                                        "spaceAddRooms.retry"
                                                    }
                                                    SpaceAddRoomStatus::Available => "action.add",
                                                }))
                                                .disabled(busy)
                                                .on_click(move |_, _, cx| {
                                                    let (space_id, child_room_id) =
                                                        (space_id.clone(), room_id.clone());
                                                    dispatch(
                                                        &store,
                                                        cx,
                                                        "add the room",
                                                        |request_id| {
                                                            CoreCommand::Room(
                                                                RoomCommand::SetSpaceChild {
                                                                    request_id,
                                                                    space_id,
                                                                    child_room_id,
                                                                },
                                                            )
                                                        },
                                                    );
                                                }),
                                            )
                                    })
                                    .collect::<Vec<_>>()
                            },
                        )
                        .track_scroll(&self.scroll),
                    )
                    .into_any_element()
            })
    }
}

/// Asks before leaving a space, with or without the rooms in it.
pub fn confirm_leave_space(
    store: Entity<Store>,
    space: &SpaceRailItem,
    with_rooms: bool,
    window: &mut Window,
    cx: &mut App,
) {
    let space_id = space.space_id.clone();
    let name = space.display_name.clone();
    let has_candidates = !space.leave_candidates.is_empty();
    let rooms: Vec<String> = if with_rooms {
        space
            .leave_candidates
            .iter()
            .map(|c| c.room_id.clone())
            .collect()
    } else {
        Vec::new()
    };
    window.open_alert_dialog(cx, move |dialog, _, _| {
        let (store, space_id, rooms) = (store.clone(), space_id.clone(), rooms.clone());
        let values = [("name", name.as_str())];
        dialog
            .title(tf("space.leaveConfirmTitle", &values))
            .description(tf(
                if has_candidates {
                    "space.leaveConfirmCopy"
                } else {
                    "space.leaveConfirmCopyNoRooms"
                },
                &values,
            ))
            .ok_text(if rooms.is_empty() {
                t("space.leaveConfirmAction")
            } else {
                tn("space.leaveConfirmActionWithRooms", rooms.len() as u64)
            })
            .ok_variant(ButtonVariant::Danger)
            .show_cancel(true)
            .cancel_text(t("dialog.cancel"))
            .on_ok(move |_, _, cx| {
                let (space_id, child_room_ids) = (space_id.clone(), rooms.clone());
                dispatch(&store, cx, "leave the space", |request_id| {
                    CoreCommand::Room(RoomCommand::LeaveSpace {
                        request_id,
                        space_id,
                        child_room_ids,
                    })
                });
                true
            })
    });
}

/// The Home button and one button per space.
pub fn rail(
    store: &Entity<Store>,
    model: &SidebarModel,
    cx: &mut Context<Sidebar>,
) -> impl IntoElement {
    let border = cx.theme().border;
    let primary = cx.theme().primary;
    let select_store = store.clone();
    let select = move |space_id: Option<String>, cx: &mut App| {
        dispatch(&select_store, cx, "switch the space", |request_id| {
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
        let label = t("workspace.home");
        div()
            .id("space-home")
            .test_support()
            .role(Role::Button)
            .aria_label(label.clone())
            .relative()
            .h(rems(1.75))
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
            .child(label)
            .when(attention > 0, |this| this.child(attention_dot(cx)))
            .on_click(move |_, _, cx| select(None, cx))
    };
    let order: Vec<String> = model
        .space_rail
        .iter()
        .map(|s| s.space_id.clone())
        .collect();
    h_flex()
        .flex_none()
        .w_full()
        .flex_wrap()
        .gap_1()
        .px_2()
        .pb_2()
        .child(home)
        .children(model.space_rail.iter().map(|space| {
            let (menu_store, item) = (store.clone(), space.clone());
            let order = order.clone();
            let id = space.space_id.clone();
            let select = select.clone();
            let tooltip: SharedString = space.display_name.clone().into();
            div()
                .id(SharedString::from(format!("space-{id}")))
                .test_support()
                .role(Role::Button)
                .aria_label(tooltip.clone())
                .relative()
                .size(rems(1.75))
                .flex()
                .items_center()
                .justify_center()
                .rounded_md()
                .border_1()
                .border_color(if space.is_active { primary } else { border })
                .hover(|this| this.bg(cx.theme().list_hover))
                .cursor_pointer()
                .tooltip(move |window, cx| {
                    gpui_kit::component::tooltip::Tooltip::new(tooltip.clone()).build(window, cx)
                })
                .child(avatar::space_avatar(
                    store,
                    space.avatar.as_ref(),
                    &space.display_name,
                    &space.space_id,
                    20.,
                    cx,
                ))
                .when(space.unread_count > 0, |this| this.child(attention_dot(cx)))
                .on_click(move |_, _, cx| select(Some(id.clone()), cx))
                .context_menu(move |menu, _, _| space_menu(menu, &menu_store, &item, &order))
        }))
}

fn space_menu(
    menu: gpui_kit::component::menu::PopupMenu,
    store: &Entity<Store>,
    space: &SpaceRailItem,
    order: &[String],
) -> gpui_kit::component::menu::PopupMenu {
    let id = space.space_id.clone();
    let open = |label: &'static str, panel: Panel| {
        PopupMenuItem::new(t(label)).on_click(move |_, _, cx| panels::open(panel.clone(), cx))
    };
    let mut menu = menu
        .item(open(
            "context.openSpaceInfo",
            Panel::RoomInfo {
                room_id: id.clone(),
            },
        ))
        .item(open(
            "room.people",
            Panel::People {
                room_id: id.clone(),
            },
        ))
        .item(open(
            "room.invitePeople",
            Panel::RoomInfo {
                room_id: id.clone(),
            },
        ));
    {
        let (store, id) = (store.clone(), id.clone());
        menu = menu.item(PopupMenuItem::new(t("spaceAddRooms.action")).on_click(
            move |_, window, cx| open_add_existing(store.clone(), id.clone(), window, cx),
        ));
    }
    menu = menu.separator();
    for (label, step) in [("Move up", -1isize), ("Move down", 1)] {
        if let Some(next) = moved_order(order, &id, step) {
            let store = store.clone();
            // No catalogue id for reordering.
            menu = menu.item(PopupMenuItem::new(label).on_click(move |_, _, cx| {
                let space_ids = next.clone();
                dispatch(&store, cx, "reorder the spaces", |request_id| {
                    CoreCommand::Room(RoomCommand::ReorderSpaces {
                        request_id,
                        space_ids,
                    })
                });
            }));
        }
    }
    menu = menu.separator();
    for with_rooms in [false, true] {
        if with_rooms && space.leave_candidates.is_empty() {
            continue;
        }
        let (store, space) = (store.clone(), space.clone());
        let label = if with_rooms {
            tn(
                "space.leaveConfirmActionWithRooms",
                space.leave_candidates.len() as u64,
            )
        } else {
            t("context.leaveSpace")
        };
        menu = menu.item(
            PopupMenuItem::new(label)
                .danger()
                .on_click(move |_, window, cx| {
                    confirm_leave_space(store.clone(), &space, with_rooms, window, cx)
                }),
        );
    }
    menu
}

#[cfg(test)]
mod tests {
    use super::*;

    #[core::prelude::v1::test]
    fn moving_swaps_neighbours_and_stops_at_the_ends() {
        let order: Vec<String> = ["a", "b", "c"].iter().map(|s| s.to_string()).collect();
        assert_eq!(moved_order(&order, "b", 1).unwrap(), ["a", "c", "b"]);
        assert_eq!(moved_order(&order, "b", -1).unwrap(), ["b", "a", "c"]);
        assert!(moved_order(&order, "a", -1).is_none());
        assert!(moved_order(&order, "c", 1).is_none());
        assert!(moved_order(&order, "x", 1).is_none());
    }
}

/// Core's one-time offer to join a newly joined space's suggested rooms
/// (#1410). The rooms are Core's; the join command carries none, so this view
/// can neither widen nor narrow what is joined. Nothing is joined until the
/// user chooses Join all.
pub fn open_suggested_offer(
    store: Entity<Store>,
    shown: Rc<std::cell::Cell<bool>>,
    window: &mut Window,
    cx: &mut App,
) {
    shown.set(true);
    let view = cx.new(|cx| SuggestedOffer::new(store, shown, cx));
    window.open_dialog(cx, move |dialog, _, cx| {
        dialog
            .title(view.read(cx).title(cx))
            .w(px(440.))
            .on_ok(|_, _, _| false)
            .child(view.clone())
    });
}

struct SuggestedOffer {
    store: Entity<Store>,
    shown: Rc<std::cell::Cell<bool>>,
    _observe: Subscription,
}

impl Drop for SuggestedOffer {
    fn drop(&mut self) {
        self.shown.set(false);
    }
}

impl SuggestedOffer {
    fn new(store: Entity<Store>, shown: Rc<std::cell::Cell<bool>>, cx: &mut Context<Self>) -> Self {
        let _observe = cx.observe(&store, |_, _, cx| cx.notify());
        Self {
            store,
            shown,
            _observe,
        }
    }

    fn space_name(&self, space_id: &str, cx: &App) -> String {
        compose_sidebar_for_state(self.store.read(cx).state())
            .space_rail
            .iter()
            .find(|space| space.space_id == space_id)
            .map(|space| space.display_name.clone())
            .unwrap_or_else(|| space_id.to_string())
    }

    fn title(&self, cx: &App) -> SharedString {
        match &self.store.read(cx).state().space_children.suggested_offer {
            SuggestedRoomsOffer::Completed { .. } => t("suggestedRooms.resultTitle"),
            SuggestedRoomsOffer::Offered { space_id, .. }
            | SuggestedRoomsOffer::Joining { space_id, .. } => tf(
                "suggestedRooms.offerTitle",
                &[("space", &self.space_name(space_id, cx))],
            ),
            SuggestedRoomsOffer::None => SharedString::default(),
        }
    }
}

impl Render for SuggestedOffer {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let state = self.store.read(cx).state().clone();
        let muted = cx.theme().muted_foreground;
        let offer = state.space_children.suggested_offer.clone();
        let (space_id, copy, joining, entries, done): (
            String,
            SharedString,
            bool,
            Vec<(String, Option<SharedString>)>,
            bool,
        ) = match &offer {
            SuggestedRoomsOffer::None => {
                window.close_dialog(cx);
                return div().into_any_element();
            }
            SuggestedRoomsOffer::Offered { space_id, rooms } => (
                space_id.clone(),
                t("suggestedRooms.offerCopy"),
                false,
                rooms
                    .iter()
                    .map(|r| (r.display_name.clone(), None))
                    .collect(),
                false,
            ),
            SuggestedRoomsOffer::Joining {
                space_id, rooms, ..
            } => (
                space_id.clone(),
                t("suggestedRooms.offerCopy"),
                true,
                rooms
                    .iter()
                    .map(|r| (r.display_name.clone(), None))
                    .collect(),
                false,
            ),
            SuggestedRoomsOffer::Completed { space_id, results } => (
                space_id.clone(),
                t("suggestedRooms.resultCopy"),
                false,
                results
                    .iter()
                    .map(|r| {
                        let note = match &r.failure {
                            Some(failure) => tf(
                                "suggestedRooms.failed",
                                &[("reason", &format!("{failure:?}"))],
                            ),
                            None => t("suggestedRooms.joined"),
                        };
                        (r.display_name.clone(), Some(note))
                    })
                    .collect(),
                true,
            ),
        };
        let list = v_flex()
            .id("suggested-offer-list")
            .gap_1()
            .max_h(rems(14.))
            .overflow_y_scroll()
            .children(
                entries
                    .into_iter()
                    .enumerate()
                    .map(|(index, (name, note))| {
                        h_flex()
                            .id(("suggested-offer-room", index))
                            .gap_2()
                            .justify_between()
                            .child(div().min_w_0().truncate().child(name))
                            .children(note.map(|note| {
                                div().flex_none().text_xs().text_color(muted).child(note)
                            }))
                    }),
            );
        let buttons = if done {
            let id = space_id.clone();
            let this = self.store.clone();
            h_flex().gap_2().justify_end().child(
                Button::new("suggested-done")
                    .primary()
                    .label(t("suggestedRooms.done"))
                    .on_click(move |_, window, cx| {
                        dismiss_offer(&this, id.clone(), cx);
                        window.close_dialog(cx);
                    }),
            )
        } else {
            let (skip_id, join_id) = (space_id.clone(), space_id.clone());
            let (skip, join) = (self.store.clone(), self.store.clone());
            h_flex()
                .gap_2()
                .justify_end()
                .child(
                    Button::new("suggested-skip")
                        .label(t("suggestedRooms.skip"))
                        .disabled(joining)
                        .on_click(move |_, window, cx| {
                            dismiss_offer(&skip, skip_id.clone(), cx);
                            window.close_dialog(cx);
                        }),
                )
                .child(
                    Button::new("suggested-join-all")
                        .primary()
                        .label(if joining {
                            t("suggestedRooms.joining")
                        } else {
                            t("suggestedRooms.joinAll")
                        })
                        .disabled(joining)
                        .on_click(move |_, _, cx| {
                            let space_id = join_id.clone();
                            join_offer(&join, space_id, cx);
                        }),
                )
        };
        v_flex()
            .gap_3()
            .child(div().text_sm().text_color(muted).child(copy))
            .child(list)
            .child(buttons)
            .into_any_element()
    }
}

fn dismiss_offer(store: &Entity<Store>, space_id: String, cx: &mut App) {
    dispatch(store, cx, "dismiss the suggested rooms", |request_id| {
        CoreCommand::Room(RoomCommand::DismissSuggestedSpaceRooms {
            request_id,
            space_id,
        })
    });
}

fn join_offer(store: &Entity<Store>, space_id: String, cx: &mut App) {
    dispatch(store, cx, "join the suggested rooms", |request_id| {
        CoreCommand::Room(RoomCommand::JoinSuggestedSpaceRooms {
            request_id,
            space_id,
            room_ids: Vec::new(),
        })
    });
}
