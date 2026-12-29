//! The top of the sidebar: the name of Home or of the selected space, and the
//! tools the shipped client offers in each case.

use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    base::TestTextExt as _,
    component::{
        ActiveTheme as _, Icon, Selectable as _, Sizable as _,
        button::{Button, ButtonVariants as _},
        h_flex,
        tooltip::Tooltip,
        v_flex,
    },
    *,
};
use koushi_gpui_bridge::state::{AppState, SidebarModel};

use super::{Sidebar, r};
use crate::{
    access::Access,
    i18n::{t, tf},
    panels::{self, Panel},
    settings, theme,
};

pub(crate) fn tip(text: SharedString) -> impl Fn(&mut Window, &mut App) -> AnyView + 'static {
    move |window, cx| {
        let text = text.clone();
        Tooltip::element(move |_, _| div().child(text.clone()).test_text(text.clone()))
            .build(window, cx)
    }
}

/// An icon button with a count pill on its corner.
fn tool(
    id: &'static str,
    icon: &'static str,
    label: SharedString,
    pressed: bool,
    count: u64,
    cx: &App,
    on_click: impl Fn(&mut Window, &mut App) + 'static,
) -> Div {
    let tokens = theme::tokens(cx);
    div()
        .relative()
        .flex_none()
        .child(
            Button::new(id)
                .ghost()
                .icon(Icon::empty().path(icon).size_5())
                .tooltip(label)
                .selected(pressed)
                .on_click(move |_, window, cx| on_click(window, cx)),
        )
        .when(count > 0, |this| {
            this.child(
                div()
                    .absolute()
                    .top(px(-4.))
                    .right(px(-9.))
                    .h(px(18.))
                    .min_w(px(18.))
                    .px(px(3.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded_full()
                    .border_2()
                    .border_color(cx.theme().sidebar)
                    .bg(rgb(tokens.unread))
                    .text_color(white())
                    .text_size(px(11.))
                    .line_height(relative(1.))
                    .font_weight(FontWeight::BOLD)
                    .child(if count > 99 {
                        "99+".to_owned()
                    } else {
                        count.to_string()
                    }),
            )
        })
}

impl Sidebar {
    pub(super) fn header(
        &self,
        state: &AppState,
        model: &SidebarModel,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let space = model.space_rail.iter().find(|space| space.is_active);
        let name = space.map_or_else(
            || model.account_home.display_name.clone(),
            |space| space.display_name.clone(),
        );
        let access = space.map(Access::of_space);
        let muted = cx.theme().muted_foreground;
        let store = self.store.clone();

        let mut context = h_flex().flex_1().min_w_0().gap_1().items_center();
        match space {
            Some(space) => {
                let joined = state.space_members.space_joined.len();
                let child_only = state.space_members.child_room_only.len();
                let label = tf(
                    "spaceMembers.navAccessible",
                    &[
                        ("joined", &joined.to_string()),
                        ("childOnly", &child_only.to_string()),
                    ],
                );
                let space_id = space.space_id.clone();
                context = context.child(
                    Button::new("space-members")
                        .ghost()
                        .small()
                        .icon(Icon::empty().path("icons/users.svg"))
                        .label(if child_only > 0 {
                            format!("{joined} · +{child_only}")
                        } else {
                            joined.to_string()
                        })
                        .tooltip(label)
                        .on_click(move |_, _, cx| {
                            panels::open(
                                Panel::People {
                                    room_id: space_id.clone(),
                                },
                                cx,
                            )
                        }),
                );
            }
            None => {
                context = context
                    .child(tool(
                        "header-activity",
                        "icons/activity.svg",
                        t("workspace.activity"),
                        self.activity_open,
                        0,
                        cx,
                        cx.listener_fn(|this, window, cx| this.open_activity(window, cx)),
                    ))
                    .child(tool(
                        "header-explore",
                        "icons/compass.svg",
                        t("workspace.explore"),
                        false,
                        0,
                        cx,
                        cx.listener_fn(|_, _, cx| cx.emit(super::SidebarEvent::OpenExplore)),
                    ))
                    .child(tool(
                        "header-invites",
                        "icons/bell.svg",
                        t("workspace.invites"),
                        false,
                        state.invites.len() as u64,
                        cx,
                        cx.listener_fn(|this, window, cx| this.reveal_invitations(window, cx)),
                    ));
            }
        }

        let space_id = space.map(|space| space.space_id.clone());
        let end = h_flex()
            .flex_none()
            .gap_1()
            .items_center()
            .child(tool(
                "header-threads",
                "icons/message-square.svg",
                t("workspace.threads"),
                false,
                0,
                cx,
                {
                    let space_id = space_id.clone();
                    move |_, cx| {
                        // Scope key as the shipped client: home, space:<id>.
                        let room_id = match &space_id {
                            Some(id) => format!("space:{id}"),
                            None => "home".to_owned(),
                        };
                        panels::open(Panel::Threads { room_id }, cx)
                    }
                },
            ))
            .child(tool(
                "header-scheduled",
                "icons/clock-3.svg",
                t("workspace.scheduledMessages"),
                false,
                0,
                cx,
                |_, cx| panels::open(Panel::ScheduledSends, cx),
            ))
            .child(tool(
                "header-info",
                "icons/settings.svg",
                t("workspace.spaceInfoSettings"),
                false,
                0,
                cx,
                move |window, cx| match space_id.clone() {
                    Some(room_id) => panels::open(Panel::RoomInfo { room_id }, cx),
                    None => {
                        settings::SettingsDialog::open(store.clone(), window, cx);
                    }
                },
            ));

        v_flex()
            .flex_none()
            .w_full()
            .min_h(r(62.))
            .px(r(16.))
            .py(r(4.))
            .gap(r(6.))
            .justify_center()
            .border_b_1()
            .border_color(cx.theme().border)
            .child(
                h_flex()
                    .min_w_0()
                    .gap(r(6.))
                    .items_center()
                    .when_some(access.as_ref(), |this, access| {
                        let description = access.description.clone();
                        this.child(
                            div()
                                .id("space-access-icon")
                                .flex_none()
                                .text_color(muted)
                                .tooltip(tip(description))
                                .child(access.icon().small()),
                        )
                    })
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .text_size(r(20.))
                            .font_weight(FontWeight::BOLD)
                            .child(name),
                    )
                    .when_some(access, |this, access| {
                        this.child(
                            div()
                                .id("space-access-pill")
                                .flex_none()
                                .h(px(18.))
                                .px(px(7.))
                                .flex()
                                .items_center()
                                .rounded_full()
                                .border_1()
                                .border_color(cx.theme().border)
                                .text_xs()
                                .line_height(relative(1.))
                                .text_color(muted)
                                .whitespace_nowrap()
                                .tooltip(tip(access.description.clone()))
                                .child(access.label),
                        )
                    }),
            )
            .child(h_flex().gap_1().items_center().child(context).child(end))
    }
}

impl Sidebar {
    fn open_activity(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        cx.emit(super::SidebarEvent::OpenActivity);
    }

    /// The bell opens the invitations main pane.
    fn reveal_invitations(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        cx.emit(super::SidebarEvent::OpenInvites);
    }
}

/// A closure for a tool button that needs the sidebar.
trait ListenerFn {
    fn listener_fn(
        &self,
        f: impl Fn(&mut Sidebar, &mut Window, &mut Context<Sidebar>) + 'static,
    ) -> impl Fn(&mut Window, &mut App) + 'static;
}

impl ListenerFn for Context<'_, Sidebar> {
    fn listener_fn(
        &self,
        f: impl Fn(&mut Sidebar, &mut Window, &mut Context<Sidebar>) + 'static,
    ) -> impl Fn(&mut Window, &mut App) + 'static {
        let weak = self.entity().downgrade();
        move |window, cx| {
            let _ = weak.update(cx, |this, cx| f(this, window, cx));
        }
    }
}
