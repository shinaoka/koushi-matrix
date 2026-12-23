//! The preview of one invitation: who invites, what the room is, accept or
//! decline.

use gpui_kit::{
    component::{
        ActiveTheme as _, WindowExt as _,
        button::{Button, ButtonVariants as _},
        h_flex, v_flex,
    },
    *,
};
use koushi_gpui_bridge::{
    protocol::{CoreCommand, RoomCommand},
    state::InvitePreview,
};

use super::dispatch;
use crate::{
    avatar,
    i18n::{t, tf},
    store::Store,
};

pub fn open(store: Entity<Store>, invite: InvitePreview, window: &mut Window, cx: &mut App) {
    window.open_dialog(cx, move |dialog, _, cx| {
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
        let (accept_store, decline_store) = (store.clone(), store.clone());
        let (accept, decline) = (invite.room_id.clone(), invite.room_id.clone());
        let body = v_flex()
            .gap_2()
            .child(
                h_flex()
                    .gap_3()
                    .items_center()
                    .child(avatar::avatar(
                        &store,
                        invite.avatar.as_ref(),
                        &invite.display_name,
                        &invite.room_id,
                        40.,
                        cx,
                    ))
                    .child(
                        v_flex()
                            .min_w_0()
                            .child(
                                div()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .truncate()
                                    .child(invite.display_name.clone()),
                            )
                            .child(div().text_xs().text_color(muted).child(inviter)),
                    ),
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
            )
            .child(
                h_flex()
                    .gap_2()
                    .justify_end()
                    .child(
                        Button::new("invite-decline")
                            .label(t("invite.decline"))
                            .on_click(move |_, window, cx| {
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
                                crate::ui::close_dialog(window, cx);
                            }),
                    )
                    .child(
                        Button::new("invite-accept")
                            .primary()
                            .label(t("invite.accept"))
                            .on_click(move |_, window, cx| {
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
                                crate::ui::close_dialog(window, cx);
                            }),
                    ),
            );
        dialog
            .title(t("invite.preview"))
            .w(px(420.))
            .on_ok(|_, _, _| false)
            .child(body)
    });
}
