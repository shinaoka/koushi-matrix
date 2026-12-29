//! Spaces: the menu of the rail, adding existing rooms,
//! leaving. The space's own rooms (joined, not joined, suggested) are the
//! sections of the room list while it is selected.

use std::rc::Rc;

use gpui_kit::{
    base::TestTextExt as _,
    component::{
        ActiveTheme as _, Disableable as _, Sizable as _, VirtualListScrollHandle, WindowExt as _,
        button::{Button, ButtonVariants as _},
        checkbox::Checkbox,
        h_flex,
        input::{Input, InputEvent, InputState},
        menu::PopupMenuItem,
        radio::RadioGroup,
        scroll::ScrollableElement as _,
        v_flex, v_virtual_list,
    },
    prelude::FluentBuilder as _,
    *,
};
use koushi_gpui_bridge::{
    protocol::{CoreCommand, RoomCommand},
    state::{
        OperationFailureKind, RoomNamePlaceholder, SpaceAddRoomCandidate, SpaceAddRoomStatus,
        SpaceLeaveCandidate, SpaceRailItem, SuggestedRoomsOffer, compose_sidebar_for_state,
        normalize_cjk_search_text,
    },
};

use crate::{
    avatar,
    i18n::{t, tf, tn},
    panels::{self, Panel},
    sidebar::dispatch,
    store::Store,
    ui,
};

/// The inline error shown on a row of Add existing room when linking failed.
pub fn add_room_failure_text(reason: OperationFailureKind) -> SharedString {
    match reason {
        OperationFailureKind::Forbidden => t("spaceAddRooms.failedForbidden"),
        other => tf(
            "spaceAddRooms.failed",
            &[("reason", &crate::explore::failure_text(other))],
        ),
    }
}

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

/// The rail order after dropping `id` on `target`, whose place it takes, or
/// `None` when nothing moves.
pub fn dropped_order(order: &[String], id: &str, target: &str) -> Option<Vec<String>> {
    let from = order.iter().position(|space| space == id)?;
    let to = order.iter().position(|space| space == target)?;
    if from == to {
        return None;
    }
    let mut out = order.to_vec();
    let moved = out.remove(from);
    out.insert(to, moved);
    Some(out)
}

/// Asks Core for this order of the rail, which every client of the account has.
pub(crate) fn reorder(store: &Entity<Store>, space_ids: Vec<String>, cx: &mut App) {
    dispatch(store, cx, "reorder the spaces", |request_id| {
        CoreCommand::Room(RoomCommand::ReorderSpaces {
            request_id,
            space_ids,
        })
    });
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

pub struct AddExisting {
    store: Entity<Store>,
    space_id: String,
    search: Entity<InputState>,
    scroll: VirtualListScrollHandle,
    _subscriptions: Vec<Subscription>,
}

impl AddExisting {
    pub fn new(
        store: Entity<Store>,
        space_id: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let search = crate::ui::text_input("spaceAddRooms.search", window, cx);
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
    fn rows(&self, cx: &App) -> Vec<SpaceAddRoomCandidate> {
        let model = crate::sidebar::space_add_rooms(&self.store, cx);
        match model {
            Some(model) if model.space_id == self.space_id => {
                matching_candidates(model.candidates, &self.search.read(cx).value())
            }
            _ => Vec::new(),
        }
    }
}

fn matching_candidates(
    candidates: Vec<SpaceAddRoomCandidate>,
    query: &str,
) -> Vec<SpaceAddRoomCandidate> {
    let needle = normalize_cjk_search_text(query.trim());
    candidates
        .into_iter()
        .filter(|candidate| {
            needle.is_empty()
                || normalize_cjk_search_text(&candidate.display_name).contains(&needle)
        })
        .collect()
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
                .map(|room| {
                    let h = if matches!(room.status, SpaceAddRoomStatus::Failed { .. }) {
                        rems(3.75)
                    } else {
                        rems(2.5)
                    };
                    size(px(1.), h.to_pixels(rem))
                })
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
                    .relative()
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
                                        let failure = match status {
                                            SpaceAddRoomStatus::Failed { reason } => {
                                                Some(add_room_failure_text(reason))
                                            }
                                            _ => None,
                                        };
                                        let row_height = if failure.is_some() {
                                            rems(3.75)
                                        } else {
                                            rems(2.5)
                                        };
                                        h_flex()
                                            .h(row_height)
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
                                                v_flex()
                                                    .flex_1()
                                                    .min_w_0()
                                                    .child(
                                                        div()
                                                            .truncate()
                                                            .child(room.display_name.clone()),
                                                    )
                                                    .when_some(failure, |this, text| {
                                                        this.child(
                                                            ui::problem(text.clone(), cx)
                                                                .test_text(text),
                                                        )
                                                    }),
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
                    .vertical_scrollbar(&self.scroll)
                    .into_any_element()
            })
    }
}

/// Which of a space's rooms are left with it.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum LeaveChoice {
    #[default]
    SpaceOnly,
    All,
    Selected,
}

/// The rooms to leave along with the space: none, all of Core's candidates,
/// or those ticked (kept in Core's order).
pub fn rooms_to_leave(
    choice: LeaveChoice,
    candidates: &[SpaceLeaveCandidate],
    ticked: &std::collections::HashSet<String>,
) -> Vec<String> {
    candidates
        .iter()
        .filter(|c| match choice {
            LeaveChoice::SpaceOnly => false,
            LeaveChoice::All => true,
            LeaveChoice::Selected => ticked.contains(&c.room_id),
        })
        .map(|c| c.room_id.clone())
        .collect()
}

fn candidate_label(candidate: &SpaceLeaveCandidate) -> SharedString {
    match &candidate.display_name_placeholder {
        Some(RoomNamePlaceholder::Empty) => t("room.namePlaceholderEmpty"),
        Some(RoomNamePlaceholder::EmptyWas { previous_names }) => tf(
            "room.namePlaceholderEmptyWas",
            &[("previousNames", previous_names)],
        ),
        None => candidate.display_name.clone().into(),
    }
}

/// Asks before leaving a space, and which of its rooms to leave with it.
pub fn confirm_leave_space(
    store: Entity<Store>,
    space: &SpaceRailItem,
    window: &mut Window,
    cx: &mut App,
) {
    let name = space.display_name.clone();
    let view = cx.new(|_| LeaveSpace {
        store,
        space_id: space.space_id.clone(),
        name: name.clone(),
        candidates: space.leave_candidates.clone(),
        choice: LeaveChoice::default(),
        ticked: Default::default(),
    });
    window.open_dialog(cx, move |dialog, _, _| {
        dialog
            .title(tf("space.leaveConfirmTitle", &[("name", name.as_str())]))
            .w(px(460.))
            .on_ok(|_, _, _| false)
            .child(view.clone())
    });
}

struct LeaveSpace {
    store: Entity<Store>,
    space_id: String,
    name: String,
    candidates: Vec<SpaceLeaveCandidate>,
    choice: LeaveChoice,
    ticked: std::collections::HashSet<String>,
}

const LEAVE_CHOICES: [LeaveChoice; 3] = [
    LeaveChoice::SpaceOnly,
    LeaveChoice::All,
    LeaveChoice::Selected,
];

impl LeaveSpace {
    fn confirm(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let child_room_ids = rooms_to_leave(self.choice, &self.candidates, &self.ticked);
        let space_id = self.space_id.clone();
        dispatch(&self.store, cx, "leave the space", |request_id| {
            CoreCommand::Room(RoomCommand::LeaveSpace {
                request_id,
                space_id,
                child_room_ids,
            })
        });
        crate::ui::close_dialog(window, cx);
    }
}

impl Render for LeaveSpace {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let muted = cx.theme().muted_foreground;
        let count = self.candidates.len();
        let chosen = rooms_to_leave(self.choice, &self.candidates, &self.ticked).len();
        let copy = tf(
            if count > 0 {
                "space.leaveConfirmCopy"
            } else {
                "space.leaveConfirmCopyNoRooms"
            },
            &[("name", self.name.as_str())],
        );
        v_flex()
            .w_full()
            .min_w_0()
            .gap_3()
            .child(div().text_sm().child(copy))
            .when(count > 0, |this| {
                this.child(
                    v_flex()
                        .gap_1()
                        .child(
                            div()
                                .text_xs()
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(muted)
                                .child(t("space.leaveRoomsChoice")),
                        )
                        .child(
                            RadioGroup::new("leave-space-rooms")
                                .child(t("space.leaveSpaceOnly"))
                                .child(tf("space.leaveAllRooms", &[("count", &count.to_string())]))
                                .child(t("space.leaveSelectedRooms"))
                                .selected_index(
                                    LEAVE_CHOICES.iter().position(|c| *c == self.choice),
                                )
                                .on_change(cx.listener(|this, index: &usize, _, cx| {
                                    this.choice = LEAVE_CHOICES[*index];
                                    cx.notify();
                                })),
                        ),
                )
            })
            .when(self.choice != LeaveChoice::SpaceOnly, |this| {
                this.child(
                    v_flex()
                        .max_h(rems(16.))
                        .overflow_y_scrollbar()
                        .id("leave-space-list")
                        .gap_1()
                        .children(self.candidates.iter().enumerate().map(|(i, candidate)| {
                            let room_id = candidate.room_id.clone();
                            let all = self.choice == LeaveChoice::All;
                            h_flex()
                                .w_full()
                                .gap_2()
                                .items_center()
                                .child(
                                    Checkbox::new(("leave-room", i))
                                        .checked(all || self.ticked.contains(&candidate.room_id))
                                        .disabled(all)
                                        .label(candidate_label(candidate))
                                        .on_click(cx.listener(
                                            move |this, ticked: &bool, _, cx| {
                                                if *ticked {
                                                    this.ticked.insert(room_id.clone());
                                                } else {
                                                    this.ticked.remove(&room_id);
                                                }
                                                cx.notify();
                                            },
                                        )),
                                )
                                .when(candidate.in_other_space, |this| {
                                    this.child(
                                        div()
                                            .flex_none()
                                            .text_xs()
                                            .text_color(muted)
                                            .child(t("space.leaveRoomInOtherSpace")),
                                    )
                                })
                        })),
                )
            })
            .child(
                h_flex()
                    .justify_end()
                    .gap_2()
                    .child(
                        Button::new("leave-space-cancel")
                            .label(t("dialog.cancel"))
                            .on_click(|_, window, cx| crate::ui::close_dialog(window, cx)),
                    )
                    .child(
                        Button::new("leave-space-confirm")
                            .danger()
                            .label(if chosen > 0 {
                                tn("space.leaveConfirmActionWithRooms", chosen as u64)
                            } else {
                                t("space.leaveConfirmAction")
                            })
                            .on_click(cx.listener(|this, _, window, cx| this.confirm(window, cx))),
                    ),
            )
    }
}

/// The menu of a space's tile: info, people, order and leaving.
pub(crate) fn space_menu(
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
    for (id_text, step) in [("space.moveUp", -1isize), ("space.moveDown", 1)] {
        let label = t(id_text);
        if let Some(next) = moved_order(order, &id, step) {
            let store = store.clone();
            menu = menu.item(PopupMenuItem::new(label).on_click(move |_, _, cx| {
                reorder(&store, next.clone(), cx);
            }));
        }
    }
    menu = menu.separator();
    {
        let (store, space) = (store.clone(), space.clone());
        menu = menu.item(
            PopupMenuItem::new(t("context.leaveSpace"))
                .danger()
                .on_click(move |_, window, cx| {
                    confirm_leave_space(store.clone(), &space, window, cx)
                }),
        );
    }
    menu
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
    ended: bool,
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
            ended: false,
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
                // Once: it is still drawn on its way out.
                if !std::mem::replace(&mut self.ended, true) {
                    crate::ui::close_dialog(window, cx);
                }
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
            .gap_1()
            .max_h(rems(14.))
            .overflow_y_scrollbar()
            .id("suggested-offer-list")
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
                        crate::ui::close_dialog(window, cx);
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
                            crate::ui::close_dialog(window, cx);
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

#[cfg(test)]
mod tests {
    use super::*;

    #[core::prelude::v1::test]
    fn add_existing_rooms_matches_either_width() {
        let candidate = |id: &str, name: &str| SpaceAddRoomCandidate {
            room_id: id.into(),
            display_name: name.into(),
            avatar: None,
            status: SpaceAddRoomStatus::Available,
        };
        let candidates = vec![
            candidate("!full:example.invalid", "ＡＢＣ研究室"),
            candidate("!half:example.invalid", "ABC研究室"),
        ];
        let ids = |query: &str| -> Vec<String> {
            matching_candidates(candidates.clone(), query)
                .into_iter()
                .map(|candidate| candidate.room_id)
                .collect()
        };
        assert_eq!(
            ids("abc"),
            ["!full:example.invalid", "!half:example.invalid"]
        );
        assert_eq!(
            ids("ａｂｃ"),
            ["!full:example.invalid", "!half:example.invalid"]
        );
    }

    #[core::prelude::v1::test]
    fn moving_swaps_neighbours_and_stops_at_the_ends() {
        let order: Vec<String> = ["a", "b", "c"].iter().map(|s| s.to_string()).collect();
        assert_eq!(moved_order(&order, "b", 1).unwrap(), ["a", "c", "b"]);
        assert_eq!(moved_order(&order, "b", -1).unwrap(), ["b", "a", "c"]);
        assert!(moved_order(&order, "a", -1).is_none());
        assert!(moved_order(&order, "c", 1).is_none());
        assert!(moved_order(&order, "x", 1).is_none());
    }

    #[core::prelude::v1::test]
    fn a_dropped_space_takes_the_place_of_the_one_under_it() {
        let order: Vec<String> = ["a", "b", "c", "d"].iter().map(|s| s.to_string()).collect();
        assert_eq!(
            dropped_order(&order, "a", "c").unwrap(),
            ["b", "c", "a", "d"]
        );
        assert_eq!(
            dropped_order(&order, "d", "b").unwrap(),
            ["a", "d", "b", "c"]
        );
        assert!(dropped_order(&order, "b", "b").is_none());
        assert!(dropped_order(&order, "x", "b").is_none());
        assert!(dropped_order(&order, "b", "x").is_none());
    }
}
