//! The vertical rail: Home, saved messages, the spaces, creating one, and the
//! account. Sizes and roles are those of `.workspace-rail` in `styles.css`.

use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    component::{
        ActiveTheme as _, Icon, IconName,
        button::{Button, ButtonVariants as _},
        menu::{ContextMenuExt as _, DropdownMenu as _, PopupMenuItem},
        scroll::ScrollableElement as _,
        v_flex,
    },
    *,
};
use koushi_gpui_bridge::{
    protocol::{CoreCommand, RoomCommand},
    state::{AppState, SessionState, SidebarModel, SpaceRailItem},
};

use crate::{
    access::Access,
    app::KoushiApp,
    avatar,
    i18n::{t, tf},
    rail_overflow, room_dialogs, settings,
    sidebar::{dispatch, header_tip},
    spaces,
    store::Store,
    theme::{self, Tokens},
};

/// A space on its way to another place in the rail.
struct DraggedSpace(String);

/// The space last picked up, which stays pale in its place meanwhile.
struct PickedUp(String);
impl Global for PickedUp {}

/// The face of a space, under the pointer that moves it.
struct Moving {
    store: Entity<Store>,
    space: SpaceRailItem,
    label: Option<String>,
}

impl Render for Moving {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .size(px(CONTROL))
            .flex()
            .items_center()
            .justify_center()
            .rounded(px(8.))
            .bg(rgb(theme::tokens(cx).rail_item))
            .opacity(0.9)
            .child(face(&self.store, &self.space, self.label.as_deref(), cx))
    }
}

/// What the user calls a space on this device: its icon, else its name.
fn local_label(state: &AppState, space: &SpaceRailItem) -> Option<String> {
    let local = state
        .navigation
        .space_local_presentations
        .0
        .get(&space.space_id)?;
    [&local.icon, &local.name]
        .into_iter()
        .flatten()
        .map(|text| text.trim())
        .find(|text| !text.is_empty())
        .map(str::to_owned)
}

fn face(store: &Entity<Store>, space: &SpaceRailItem, label: Option<&str>, cx: &mut App) -> Div {
    let (image, id) = (space.avatar.as_ref(), &space.space_id);
    match label {
        Some(label) => avatar::labelled_space_avatar(store, image, label, id, 30., cx),
        None => avatar::space_avatar(store, image, &space.display_name, id, 30., cx),
    }
}

pub const WIDTH: f32 = 72.;
const CONTROL: f32 = 44.;

/// A 44-point square control; `fill` is its background.
macro_rules! tile {
    ($id:expr, $label:expr, $active:expr, $fill:expr, $ring:expr $(,)?) => {
        div()
            .id($id)
            .test_support()
            .role(Role::Button)
            .aria_label($label)
            .aria_selected($active)
            .relative()
            .flex()
            .flex_none()
            .items_center()
            .justify_center()
            .size(px(CONTROL))
            .rounded(px(8.))
            .border_2()
            .border_color($ring.unwrap_or_else(transparent_black))
            .bg($fill)
            .cursor_pointer()
    };
}

fn hsla_of(colour: u32) -> Hsla {
    rgb(colour).into()
}

/// A count on a corner of a tile, ringed in the rail's colour.
fn corner(count: u64, colour: u32, top: bool, rail: u32) -> Div {
    div()
        .absolute()
        .when(top, |this| this.top(px(-3.)))
        .when(!top, |this| this.bottom(px(-3.)))
        .right(px(-3.))
        .h(px(18.))
        .min_w(px(18.))
        .px(px(3.))
        .flex()
        .items_center()
        .justify_center()
        .rounded_full()
        .border_2()
        .border_color(rgb(rail))
        .bg(rgb(colour))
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

/// Height of the marker over an edge of the list.
const MARKER: f32 = 22.;

/// The spaces as the last frame laid them out, and the view on them. The
/// handle gives the places before scrolling, so they are those in the content.
fn measured(
    scroll: &ScrollHandle,
    rail: &[SpaceRailItem],
) -> (Vec<rail_overflow::Item>, rail_overflow::Viewport) {
    let view = scroll.bounds();
    let items = rail
        .iter()
        .enumerate()
        .filter_map(|(ix, space)| {
            let bounds = scroll.bounds_for_item(ix)?;
            Some(rail_overflow::Item {
                id: space.space_id.clone(),
                top: f32::from(bounds.top() - view.top()),
                bottom: f32::from(bounds.bottom() - view.top()),
                unread: space.unread_count,
                highlight: space.highlight_count,
            })
        })
        .collect();
    let height = f32::from(view.size.height);
    let viewport = rail_overflow::Viewport {
        scroll_top: -f32::from(scroll.offset().y),
        height,
        content_height: height + f32::from(scroll.max_offset().y),
    };
    (items, viewport)
}

fn hidden_news(scroll: &ScrollHandle, rail: &[SpaceRailItem]) -> rail_overflow::Overflow {
    let (items, view) = measured(scroll, rail);
    rail_overflow::summarize(&items, view, MARKER)
}

/// A chevron over an edge of the list, which scrolls to the nearest space
/// with news beyond it.
fn marker(
    above: bool,
    edge: rail_overflow::Edge,
    scroll: &ScrollHandle,
    rail: &[SpaceRailItem],
    cx: &mut Context<KoushiApp>,
) -> Div {
    let tokens = theme::tokens(cx);
    let count = edge.count.to_string();
    let side = match (above, edge.mention) {
        (true, true) => "workspace.railMentionsAbove",
        (true, false) => "workspace.railActivityAbove",
        (false, true) => "workspace.railMentionsBelow",
        (false, false) => "workspace.railActivityBelow",
    };
    let label = tf(side, &[("count", &count)]);
    let (scroll, rail, nearest) = (scroll.clone(), rail.to_vec(), edge.nearest);
    let colour = if edge.mention {
        tokens.mention
    } else {
        tokens.rail_item
    };
    div()
        .absolute()
        .when(above, |this| this.top_0())
        .when(!above, |this| this.bottom_0())
        .left_0()
        .right_0()
        .flex()
        .justify_center()
        .child(
            div()
                .id(if above {
                    "rail-news-above"
                } else {
                    "rail-news-below"
                })
                .test_support()
                .role(Role::Button)
                .aria_label(label.clone())
                .tooltip(header_tip(label))
                .h(px(MARKER))
                .w(px(CONTROL))
                .flex()
                .items_center()
                .justify_center()
                .rounded_full()
                .border_1()
                .border_color(cx.theme().muted_foreground.opacity(0.5))
                .bg(rgb(colour))
                .text_color(if edge.mention {
                    white()
                } else {
                    cx.theme().muted_foreground
                })
                .cursor_pointer()
                .child(
                    Icon::new(if above {
                        IconName::ChevronUp
                    } else {
                        IconName::ChevronDown
                    })
                    .size(px(14.)),
                )
                .on_click(cx.listener(move |_, _, _, cx| {
                    let (items, view) = measured(&scroll, &rail);
                    let target = items.iter().find(|item| item.id == nearest);
                    if let Some(to) =
                        target.and_then(|item| rail_overflow::scroll_to(item, view, MARKER))
                    {
                        scroll.set_offset(point(px(0.), px(-to)));
                        cx.notify();
                    }
                })),
        )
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

fn account_id(state: &AppState) -> String {
    state
        .session
        .account_info()
        .map(|info| info.user_id.clone())
        .unwrap_or_default()
}

pub fn rail(
    store: &Entity<Store>,
    state: &AppState,
    model: &SidebarModel,
    saved_open: bool,
    scroll: &ScrollHandle,
    cx: &mut Context<KoushiApp>,
) -> AnyElement {
    let tokens: &'static Tokens = theme::tokens(cx);
    let theme_colours = cx.theme().clone();
    let (surface, muted, brand) = (
        theme_colours.background,
        theme_colours.muted_foreground,
        theme_colours.primary,
    );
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
        let item = &model.account_home;
        let active = item.is_active && !saved_open;
        let label = if item.attention_count == 0 {
            SharedString::from(item.display_name.clone())
        } else {
            tf(
                "workspace.homeAttention",
                &[
                    ("name", &item.display_name),
                    ("unread", &item.unread_count.to_string()),
                    ("invites", &item.invite_count.to_string()),
                ],
            )
        };
        tile!(
            "space-home",
            label,
            active,
            if active {
                hsla_of(tokens.home)
            } else {
                surface
            },
            active.then(white),
        )
        .child(
            Icon::empty()
                .path("icons/house.svg")
                .size(px(22.))
                .text_color(if active { white() } else { muted }),
        )
        .when(item.unread_count > 0, |this| {
            this.child(corner(item.unread_count, tokens.mention, true, tokens.rail))
        })
        .when(item.invite_count > 0, |this| {
            this.child(corner(
                item.invite_count,
                tokens.success,
                false,
                tokens.rail,
            ))
        })
        .on_click(cx.listener(move |this, _, window, cx| {
            this.return_to_room(window, cx);
            select(None, cx)
        }))
    };

    let saved_label = t("savedMessages.title");
    let saved = tile!(
        "rail-saved",
        saved_label.clone(),
        saved_open,
        if saved_open {
            hsla_of(tokens.brand_weak)
        } else {
            surface
        },
        saved_open.then_some(brand),
    )
    .child(
        Icon::empty()
            .path("icons/bookmark.svg")
            .size(px(22.))
            .text_color(if saved_open {
                theme_colours.foreground
            } else {
                muted
            }),
    )
    .tooltip(header_tip(saved_label))
    .on_click(cx.listener(|this, _, window, cx| this.toggle_saved(window, cx)));

    let order: Vec<String> = model
        .space_rail
        .iter()
        .map(|space| space.space_id.clone())
        .collect();
    let spaces_list = v_flex()
        .id("rail-spaces")
        .flex_1()
        .min_h_0()
        .w_full()
        .items_center()
        .gap(px(10.))
        .py(px(4.))
        .overflow_y_scroll()
        .track_scroll(scroll)
        .children(model.space_rail.iter().map(|space| {
            let (menu_store, item) = (store.clone(), space.clone());
            let order = order.clone();
            let id = space.space_id.clone();
            let select = select.clone();
            let access = Access::of_space(space);
            let active = space.is_active && !saved_open;
            let name = space.display_name.trim().to_owned();
            let label = local_label(state, space);
            let picked_up = cx.has_active_drag()
                && cx
                    .try_global::<PickedUp>()
                    .is_some_and(|picked| picked.0 == id);
            let (drop_store, drop_order, drop_id) = (store.clone(), order.clone(), id.clone());
            let (drag_store, drag_space, drag_label) =
                (store.clone(), space.clone(), label.clone());
            let tooltip = SharedString::from(format!(
                "{name}{}{}",
                t("access.conditionSummarySeparator"),
                access.description
            ));
            tile!(
                SharedString::from(format!("space-{id}")),
                SharedString::from(space.display_name.clone()),
                active,
                if active {
                    hsla_of(tokens.brand_weak)
                } else {
                    hsla_of(tokens.rail_item)
                },
                active.then_some(brand),
            )
            .map(|this| {
                let id = SharedString::from(format!("space-{}", space.space_id));
                crate::ui::tooltip_beside_menu(this, id, header_tip(tooltip), cx)
            })
            .when(picked_up, |this| this.opacity(0.58))
            .on_drag(DraggedSpace(id.clone()), move |dragged, _, _, cx| {
                cx.set_global(PickedUp(dragged.0.clone()));
                cx.new(|_| Moving {
                    store: drag_store.clone(),
                    space: drag_space.clone(),
                    label: drag_label.clone(),
                })
            })
            .drag_over::<DraggedSpace>(move |style, _, _, _| style.border_color(brand))
            .on_drop(move |dragged: &DraggedSpace, _, cx| {
                if let Some(next) = spaces::dropped_order(&drop_order, &dragged.0, &drop_id) {
                    spaces::reorder(&drop_store, next, cx);
                }
            })
            .child(face(store, space, label.as_deref(), cx))
            .child(
                div()
                    .absolute()
                    .bottom(px(1.))
                    .right(px(1.))
                    .size(px(16.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded_full()
                    .border_1()
                    .border_color(rgb(tokens.rail))
                    .bg(surface)
                    .text_color(muted)
                    .child(access.icon().size(px(10.))),
            )
            .when(space.unread_count > 0, |this| {
                this.child(corner(
                    space.unread_count,
                    tokens.mention,
                    true,
                    tokens.rail,
                ))
            })
            .on_click(cx.listener(move |this, _, window, cx| {
                this.return_to_room(window, cx);
                select(Some(id.clone()), cx)
            }))
            .context_menu(move |menu, _, _| spaces::space_menu(menu, &menu_store, &item, &order))
        }));

    let overflow = hidden_news(scroll, &model.space_rail);
    // The markers are of the last layout: a new one that differs draws again.
    let check = {
        let (scroll, spaces) = (scroll.clone(), model.space_rail.clone());
        let (drawn, app) = (overflow.clone(), cx.weak_entity());
        canvas(
            move |_, window, _| {
                if hidden_news(&scroll, &spaces) != drawn {
                    window.on_next_frame(move |_, cx| {
                        app.update(cx, |_, cx| cx.notify()).ok();
                    });
                }
            },
            |_, _, _, _| {},
        )
        .absolute()
        .size_0()
    };
    let spaces_list = div()
        .relative()
        .flex_1()
        .min_h_0()
        .w_full()
        .flex()
        .flex_col()
        .child(spaces_list)
        .children(
            overflow
                .above
                .map(|edge| marker(true, edge, scroll, &model.space_rail, cx)),
        )
        .children(
            overflow
                .below
                .map(|edge| marker(false, edge, scroll, &model.space_rail, cx)),
        )
        .child(check)
        // The 16px scrollbar track overlays the right edge of the 72px rail;
        // the tiles stay centred in the rail, so the overlap is accepted.
        .vertical_scrollbar(scroll);

    let create = {
        let store = store.clone();
        let app = cx.weak_entity();
        div()
            .size(px(CONTROL))
            .flex_none()
            .flex()
            .items_center()
            .justify_center()
            .rounded(px(8.))
            .bg(rgb(tokens.rail_item))
            .child(
                Button::new("rail-create")
                    .ghost()
                    .icon(IconName::Plus)
                    .tooltip(t("action.createSpace"))
                    .dropdown_menu(move |menu, _, _| {
                        let (a, b, c, d, e) = (
                            store.clone(),
                            store.clone(),
                            store.clone(),
                            app.clone(),
                            app.clone(),
                        );
                        menu.item(PopupMenuItem::new(t("workspace.createSpace")).on_click(
                            move |_, window, cx| {
                                room_dialogs::open_create_space(a.clone(), window, cx)
                            },
                        ))
                        .item(PopupMenuItem::new(t("dialog.createRoomTitle")).on_click(
                            move |_, window, cx| {
                                room_dialogs::open_create_room(b.clone(), window, cx)
                            },
                        ))
                        .item(PopupMenuItem::new(t("workspace.newDm")).on_click(
                            move |_, window, cx| room_dialogs::open_start_dm(c.clone(), window, cx),
                        ))
                        .item(
                            PopupMenuItem::new(t("directory.joinSectionTitle")).on_click(
                                move |_, window, cx| {
                                    d.update(cx, |app, cx| app.show_explore(true, window, cx))
                                        .ok();
                                },
                            ),
                        )
                        .separator()
                        .item(
                            PopupMenuItem::new(t("workspace.explore")).on_click(
                                move |_, window, cx| {
                                    e.update(cx, |app, cx| app.show_explore(false, window, cx))
                                        .ok();
                                },
                            ),
                        )
                    }),
            )
    };

    let account = {
        let (store, name, id) = (store.clone(), account_name(state), account_id(state));
        let picture = avatar::avatar(
            &store,
            state.profile.own.avatar.as_ref(),
            &name,
            &id,
            36.,
            cx,
        );
        div()
            .size(px(CONTROL))
            .flex_none()
            .flex()
            .items_center()
            .justify_center()
            .rounded(px(8.))
            .bg(rgb(tokens.rail_item))
            .child(
                Button::new("rail-account")
                    .ghost()
                    .size_full()
                    .p_0()
                    .child(picture)
                    .tooltip(t("workspace.userSettings"))
                    .dropdown_menu(move |menu, _, cx| {
                        let (settings_store, sign_out_store) = (store.clone(), store.clone());
                        let update_store = store.clone();
                        menu.item(PopupMenuItem::new(t("menu.appSettings")).on_click(
                            move |_, window, cx| {
                                settings::SettingsDialog::open_app(
                                    settings_store.clone(),
                                    window,
                                    cx,
                                );
                            },
                        ))
                        .item(
                            PopupMenuItem::new(t("menu.help"))
                                .on_click(|_, window, cx| settings::open_help(window, cx)),
                        )
                        .when_some(crate::updates::center(cx), |menu, _| {
                            let store = update_store.clone();
                            menu.item(PopupMenuItem::new(t("menu.checkForUpdates")).on_click(
                                move |_, window, cx| {
                                    crate::updates::check(store.clone(), window, cx)
                                },
                            ))
                        })
                        .separator()
                        .item(
                            PopupMenuItem::new(t("menu.signOut")).on_click(move |_, window, cx| {
                                settings::confirm_sign_out(sign_out_store.clone(), window, cx)
                            }),
                        )
                    }),
            )
    };

    v_flex()
        .id("workspace-rail")
        .test_support()
        .role(Role::Navigation)
        .aria_label(t("workspace.workspaces"))
        .w(px(WIDTH))
        .flex_none()
        .h_full()
        .items_center()
        .py(px(12.))
        .gap(px(10.))
        .bg(rgb(tokens.rail))
        .border_r_1()
        .border_color(cx.theme().border)
        .child(home)
        .child(saved)
        .child(div().w(px(CONTROL - 8.)).h(px(1.)).bg(cx.theme().border))
        .child(spaces_list)
        .child(create)
        .child(account)
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use core::prelude::v1::test;

    use koushi_gpui_bridge::state::{SpaceLocalPresentation, compose_sidebar_for_state};

    use super::*;

    #[test]
    fn a_space_is_labelled_with_what_the_user_calls_it() {
        let mut state = AppState::default();
        state.spaces = serde_json::from_value(serde_json::json!([{
            "space_id": "!space:example.invalid",
            "display_name": "A long official name",
            "avatar": null,
            "child_room_ids": [],
        }]))
        .unwrap();
        let label = |state: &AppState| {
            let model = compose_sidebar_for_state(state);
            local_label(state, &model.space_rail[0])
        };
        assert_eq!(label(&state), None);
        let mut call = |icon: Option<&str>, name: Option<&str>| {
            state.navigation.space_local_presentations.0.insert(
                "!space:example.invalid".into(),
                SpaceLocalPresentation {
                    name: name.map(Into::into),
                    icon: icon.map(Into::into),
                },
            );
            label(&state)
        };
        assert_eq!(call(None, Some("研究室")).as_deref(), Some("研究室"));
        assert_eq!(call(Some("🔬"), Some("研究室")).as_deref(), Some("🔬"));
        assert_eq!(call(Some(" "), Some("研究室")).as_deref(), Some("研究室"));
    }

    struct List(ScrollHandle);

    impl Render for List {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div()
                .id("list")
                .h(px(216.))
                .w(px(50.))
                .flex()
                .flex_col()
                .overflow_y_scroll()
                .track_scroll(&self.0)
                .children((0..10).map(|_| div().h(px(54.)).flex_none()))
        }
    }

    #[gpui_kit::test]
    fn places_in_the_content_do_not_move_with_the_scrolling(cx: &mut gpui_kit::TestAppContext) {
        let spaces: Vec<_> = (0..10)
            .map(|n| {
                serde_json::json!({
                    "space_id": format!("!space-{n}:example.invalid"),
                    "display_name": format!("Space {n}"),
                    "avatar": null,
                    "child_room_ids": [],
                })
            })
            .collect();
        let mut state = AppState::default();
        state.spaces = serde_json::from_value(spaces.into()).unwrap();
        let mut rail = compose_sidebar_for_state(&state).space_rail;
        rail[9].unread_count = 1;
        let handle = ScrollHandle::new();
        let (view_entity, cx) = cx.add_window_view(|_, _| List(handle.clone()));
        let mut draw = || {
            view_entity.update(cx, |_, cx| cx.notify());
            cx.run_until_parked();
        };
        draw();
        let (before, view) = measured(&handle, &rail);
        assert_eq!((before[9].top, before[9].bottom), (486., 540.));
        let overflow = rail_overflow::summarize(&before, view, MARKER);
        assert_eq!(overflow.below.map(|edge| edge.count), Some(1));

        handle.set_offset(gpui_kit::point(px(0.), px(-324.)));
        draw();
        let (after, view) = measured(&handle, &rail);
        assert_eq!(view.scroll_top, 324.);
        assert_eq!(after, before);
        assert_eq!(hidden_news(&handle, &rail), Default::default());
    }
}
