//! The invitations main pane (`.invites-pane`): header with the bell, one tab,
//! and every pending invitation with its inviter, topic and Decline / Accept.

use gpui_kit::{
    base::TestTextExt as _,
    component::{
        ActiveTheme as _,
        button::{Button, ButtonVariants as _},
        h_flex,
        scroll::ScrollableElement as _,
        v_flex,
    },
    *,
};
use koushi_gpui_bridge::{
    protocol::{CoreCommand, RoomCommand},
    state::InvitePreview,
};

use crate::{
    avatar,
    i18n::{t, tf},
    panels::ui::{Close, main_header, tab, tab_strip},
    sidebar::dispatch,
    store::Store,
};

pub fn invite_type_label(invite: &InvitePreview) -> SharedString {
    t(if invite.is_dm {
        "room.directMessage"
    } else if invite.is_space {
        "search.scopeSpace"
    } else {
        "search.scopeRoom"
    })
}

pub struct InvitesView {
    store: Entity<Store>,
    _observe: Subscription,
}

impl EventEmitter<Close> for InvitesView {}

impl InvitesView {
    pub fn new(store: Entity<Store>, cx: &mut Context<Self>) -> Self {
        let _observe = cx.observe(&store, |_, _, cx| cx.notify());
        Self { store, _observe }
    }

    fn card(&self, invite: &InvitePreview, cx: &mut Context<Self>) -> AnyElement {
        let muted = cx.theme().muted_foreground;
        let inviter = match (&invite.inviter_display_name, &invite.inviter_user_id) {
            (Some(name), _) => tf("invite.fromInviter", &[("inviter", name)]),
            (None, Some(id)) => tf("invite.fromInviter", &[("inviter", id)]),
            (None, None) => t("invite.unknownInviter"),
        };
        let topic = invite
            .topic
            .clone()
            .filter(|topic| !topic.trim().is_empty());
        let type_label = t("room.type");
        let type_value = invite_type_label(invite);
        let (accept, decline) = (invite.room_id.clone(), invite.room_id.clone());
        let (accept_store, decline_store) = (self.store.clone(), self.store.clone());
        h_flex()
            .id(SharedString::from(format!("invite-{}", invite.room_id)))
            .w_full()
            .gap_3()
            .p_3()
            .items_center()
            .border_b_1()
            .border_color(cx.theme().border)
            .child(avatar::avatar(
                &self.store,
                invite.avatar.as_ref(),
                &invite.display_name,
                &invite.room_id,
                40.,
                cx,
            ))
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .child(
                        div()
                            .font_weight(FontWeight::SEMIBOLD)
                            .truncate()
                            .child(invite.display_name.clone()),
                    )
                    .child(div().text_xs().text_color(muted).child(inviter))
                    .child(
                        h_flex()
                            .gap_1()
                            .text_xs()
                            .text_color(muted)
                            .child(div().child(type_label.clone()).test_text(type_label))
                            .child("·")
                            .child(div().child(type_value.clone()).test_text(type_value)),
                    )
                    .child(
                        div()
                            .text_sm()
                            .text_color(if topic.is_some() {
                                cx.theme().foreground
                            } else {
                                muted
                            })
                            .child(topic.unwrap_or_else(|| t("invite.noTopic").to_string())),
                    ),
            )
            .child(
                h_flex()
                    .flex_none()
                    .gap_2()
                    .child(
                        Button::new(SharedString::from(format!("decline-{}", invite.room_id)))
                            .label(t("invite.decline"))
                            .on_click(move |_, _, cx| {
                                let room_id = decline.clone();
                                dispatch(
                                    &decline_store,
                                    cx,
                                    "decline the invitation",
                                    |request_id| {
                                        CoreCommand::Room(RoomCommand::DeclineInvite {
                                            request_id,
                                            room_id,
                                        })
                                    },
                                );
                            }),
                    )
                    .child(
                        Button::new(SharedString::from(format!("accept-{}", invite.room_id)))
                            .primary()
                            .label(t("invite.accept"))
                            .on_click(move |_, _, cx| {
                                let room_id = accept.clone();
                                dispatch(
                                    &accept_store,
                                    cx,
                                    "accept the invitation",
                                    |request_id| {
                                        CoreCommand::Room(RoomCommand::AcceptInvite {
                                            request_id,
                                            room_id,
                                        })
                                    },
                                );
                            }),
                    ),
            )
            .into_any_element()
    }
}

impl Render for InvitesView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let invites = self.store.read(cx).state().invites.clone();
        let handle = cx.entity();
        let cards = invites
            .iter()
            .map(|invite| self.card(invite, cx))
            .collect::<Vec<_>>();
        v_flex()
            .id("invites-view")
            .size_full()
            .min_w_0()
            .child(main_header(
                "icons/bell.svg",
                t("workspace.invites"),
                "invites-close",
                move |_, cx| handle.update(cx, |_, cx| cx.emit(Close)),
                cx,
            ))
            .child(tab_strip(t("invite.tabs"), cx).child(tab(
                "invite-pending",
                t("invite.pendingInvites"),
                true,
                |_, _| {},
                cx,
            )))
            .child(if invites.is_empty() {
                div()
                    .p_4()
                    .text_color(cx.theme().muted_foreground)
                    .child(t("invite.noPending"))
                    .into_any_element()
            } else {
                v_flex()
                    .flex_1()
                    .overflow_y_scrollbar()
                    .id("invites-list")
                    .children(cards)
                    .into_any_element()
            })
    }
}
