//! Room details in the right column: facts, links to the other panels,
//! notification mode, invite, leave, and the settings Core lets this user edit.

use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    component::{
        ActiveTheme as _, Disableable as _, Icon,
        button::{Button, ButtonVariants as _},
        h_flex,
        input::{Input, InputEvent, InputState},
        radio::RadioGroup,
        v_flex,
    },
    *,
};
use koushi_gpui_bridge::{
    protocol::{CoreCommand, RoomCommand},
    state::{
        RoomHistoryVisibility, RoomJoinRule, RoomManagementOperationKind,
        RoomManagementOperationState, RoomNotificationMode, RoomSettingChange,
    },
};

use super::{Panel, ui::body};
use crate::ui::{fact, note, problem, section};
use crate::{
    avatar,
    i18n::{t, tf},
    settings::{HistoryExportTarget, open_history_export},
    sidebar::{confirm_leave, dispatch},
    store::Store,
};

/// Rules a person may pick here. Restricted access needs Space targets and
/// stays with the shipping editor.
const JOIN_RULES: [(RoomJoinRule, &str); 3] = [
    (RoomJoinRule::Public, "room.joinRulePublic"),
    (RoomJoinRule::Knock, "room.joinRuleKnock"),
    (RoomJoinRule::Invite, "room.joinRuleInvite"),
];

const HISTORY: [(RoomHistoryVisibility, &str); 4] = [
    (RoomHistoryVisibility::Shared, "room.historyShared"),
    (RoomHistoryVisibility::Invited, "room.historyInvited"),
    (RoomHistoryVisibility::Joined, "room.historyJoined"),
    (
        RoomHistoryVisibility::WorldReadable,
        "room.historyWorldReadable",
    ),
];

const NOTIFY: [(RoomNotificationMode, &str); 3] = [
    (RoomNotificationMode::All, "room.notifyModeAll"),
    (RoomNotificationMode::Mentions, "room.notifyModeMentions"),
    (RoomNotificationMode::Mute, "room.notifyModeMute"),
];

pub fn join_rule_label(rule: RoomJoinRule) -> SharedString {
    t(match rule {
        RoomJoinRule::Public => "room.joinRulePublic",
        RoomJoinRule::Invite => "room.joinRuleInvite",
        RoomJoinRule::Knock => "room.joinRuleKnock",
        RoomJoinRule::Restricted => "room.joinRuleRestricted",
        RoomJoinRule::KnockRestricted => "room.joinRuleKnockRestricted",
        RoomJoinRule::Private => "room.joinRulePrivate",
        RoomJoinRule::Unknown => "room.joinRuleUnknown",
    })
}

pub fn history_label(history: RoomHistoryVisibility) -> SharedString {
    HISTORY
        .iter()
        .find(|(value, _)| *value == history)
        .map(|(_, id)| t(id))
        .unwrap_or_default()
}

/// A text field that follows the homeserver value until the person edits it.
struct Synced {
    input: Entity<InputState>,
    /// The value Core last reported for the field.
    server: Option<String>,
}

pub struct RoomInfoPanel {
    store: Entity<Store>,
    room_id: String,
    name: Synced,
    topic: Synced,
    invitee: Entity<InputState>,
    invite_error: Option<SharedString>,
    _subscriptions: Vec<Subscription>,
}

fn text_input(
    placeholder: SharedString,
    grow: bool,
    window: &mut Window,
    cx: &mut Context<RoomInfoPanel>,
) -> Entity<InputState> {
    cx.new(|cx| {
        let _ = grow;
        InputState::new(window, cx).placeholder(placeholder)
    })
}

impl RoomInfoPanel {
    pub fn new(
        store: Entity<Store>,
        room_id: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let load = room_id.clone();
        dispatch(&store, cx, "load the room details", |request_id| {
            CoreCommand::Room(RoomCommand::LoadRoomSettings {
                request_id,
                room_id: load,
            })
        });
        let name = text_input(t("dialog.roomName"), false, window, cx);
        let topic = text_input(t("room.topicLabel"), true, window, cx);
        let invitee = text_input("@user:example.org".into(), false, window, cx);
        let observe = cx.observe(&store, |_, _, cx| cx.notify());
        let typing = cx.subscribe_in(
            &invitee,
            window,
            |this, input, event, window, cx| match event {
                InputEvent::Change => {
                    this.invite_error = None;
                    cx.notify();
                }
                InputEvent::PressEnter { .. }
                    if !input.update(cx, |input, _| input.is_composing()) =>
                {
                    this.invite(window, cx)
                }
                _ => {}
            },
        );
        let edits = [&name, &topic]
            .map(|input| cx.observe(input, |_, _, cx| cx.notify()))
            .into_iter();
        Self {
            store,
            room_id,
            name: Synced {
                input: name,
                server: None,
            },
            topic: Synced {
                input: topic,
                server: None,
            },
            invitee,
            invite_error: None,
            _subscriptions: [observe, typing].into_iter().chain(edits).collect(),
        }
    }

    fn invite(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let user_id = self.invitee.read(cx).value().trim().to_owned();
        if !super::people::valid_user_id(&user_id) {
            self.invite_error = Some(t("dialog.inviteInvalidMatrixId"));
            cx.notify();
            return;
        }
        let room_id = self.room_id.clone();
        dispatch(&self.store, cx, "invite the user", |request_id| {
            CoreCommand::Room(RoomCommand::InviteUser {
                request_id,
                room_id,
                user_id,
            })
        });
        self.invitee
            .update(cx, |input, cx| input.set_value("", window, cx));
    }

    fn change(&self, change: RoomSettingChange, cx: &mut Context<Self>) {
        let room_id = self.room_id.clone();
        dispatch(&self.store, cx, "change the room", |request_id| {
            CoreCommand::Room(RoomCommand::UpdateRoomSetting {
                request_id,
                room_id,
                change,
            })
        });
    }

    fn set_notifications(&self, mode: RoomNotificationMode, cx: &mut Context<Self>) {
        let room_id = self.room_id.clone();
        dispatch(&self.store, cx, "change notifications", |request_id| {
            CoreCommand::Room(RoomCommand::SetRoomNotificationMode {
                request_id,
                room_id,
                mode,
            })
        });
    }

    /// Pulls a field to the homeserver value when it changed and the person
    /// has not typed something else over the previous one.
    fn follow(
        field: &mut Synced,
        server: Option<&str>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let server = server.map(str::to_owned);
        if field.server == server {
            return;
        }
        let shown = field.input.read(cx).value();
        if shown.as_ref() == field.server.as_deref().unwrap_or("") {
            let text = server.clone().unwrap_or_default();
            field
                .input
                .update(cx, |input, cx| input.set_value(text, window, cx));
        }
        field.server = server;
    }

    fn edit_row(
        &self,
        id: &'static str,
        field: &Synced,
        enabled: bool,
        busy: bool,
        save_label: SharedString,
        to_change: fn(Option<String>) -> RoomSettingChange,
        cx: &mut Context<Self>,
    ) -> Div {
        if !enabled {
            let text = field.server.clone().unwrap_or_default();
            return v_flex().child(div().text_sm().child(if text.is_empty() {
                t("room.noTopic").to_string()
            } else {
                text
            }));
        }
        let value = field.input.read(cx).value().trim().to_owned();
        let dirty = value != field.server.as_deref().unwrap_or("").trim();
        v_flex()
            .gap_2()
            .child(Input::new(&field.input))
            .when(enabled && dirty, |this| {
                this.child(
                    h_flex().justify_end().child(
                        Button::new(id)
                            .primary()
                            .label(save_label)
                            .disabled(busy)
                            .on_click(cx.listener(move |this, _, _, cx| {
                                let value = Some(value.clone()).filter(|v| !v.is_empty());
                                this.change(to_change(value), cx)
                            })),
                    ),
                )
            })
    }
}

impl Render for RoomInfoPanel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let state = self.store.read(cx).state().clone();
        let summary = state.rooms.iter().find(|room| room.room_id == self.room_id);
        let settings = state
            .room_management
            .settings
            .as_ref()
            .filter(|settings| settings.room_id == self.room_id);
        Self::follow(
            &mut self.name,
            settings.and_then(|s| s.name.as_deref()),
            window,
            cx,
        );
        Self::follow(
            &mut self.topic,
            settings.and_then(|s| s.topic.as_deref()),
            window,
            cx,
        );

        let name = summary
            .map(|room| room.display_label.clone())
            .or_else(|| settings.and_then(|s| s.name.clone()))
            .unwrap_or_default();
        let is_dm = summary.is_some_and(|room| room.is_dm);
        let encrypted = summary.is_some_and(|room| room.is_encrypted);
        let members = summary.map(|room| room.joined_members).unwrap_or_default();
        let permissions = settings.map(|s| s.permissions);
        let can = |f: fn(&koushi_gpui_bridge::state::RoomPermissionFacts) -> bool| {
            permissions.as_ref().is_some_and(f)
        };
        let mode = state
            .room_notification_settings
            .get(&self.room_id)
            .map(|s| s.mode)
            .unwrap_or_default();
        let (busy, failed) = match &state.room_management.operation {
            RoomManagementOperationState::Pending {
                room_id, operation, ..
            } if *room_id == self.room_id
                && *operation == RoomManagementOperationKind::Settings =>
            {
                (true, false)
            }
            RoomManagementOperationState::Failed {
                room_id, operation, ..
            } if *room_id == self.room_id
                && *operation == RoomManagementOperationKind::Settings =>
            {
                (false, true)
            }
            _ => (false, false),
        };
        let has_avatar =
            settings.is_some_and(|s| s.avatar_url.as_deref().is_some_and(|u| !u.is_empty()));
        let muted = cx.theme().muted_foreground;
        let alias = settings.and_then(|s| s.canonical_alias.clone());
        let (can_name, can_topic, can_join, can_invite) = (
            can(|p| p.can_edit_settings),
            can(|p| p.can_change_topic),
            can(|p| p.can_change_join_rule),
            can(|p| p.can_invite),
        );

        let mut view = body("room-info")
            .child(
                h_flex()
                    .gap_3()
                    .items_center()
                    .child(avatar::avatar(
                        &self.store,
                        summary.and_then(|room| room.avatar.as_ref()),
                        &name,
                        &avatar::room_seed(self.store.read(cx).state(), &self.room_id),
                        48.,
                        cx,
                    ))
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .child(
                                div()
                                    .truncate()
                                    .text_lg()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child(name.clone()),
                            )
                            .when_some(alias.clone(), |this, alias| {
                                this.child(
                                    div().truncate().text_sm().text_color(muted).child(alias),
                                )
                            }),
                    ),
            )
            .child(
                v_flex()
                    .gap_1()
                    .child(fact(
                        t("room.people"),
                        tf("people.memberCount", &[("count", &members.to_string())]),
                        cx,
                    ))
                    .child(fact(
                        t("room.status"),
                        t(if encrypted {
                            "room.statusEncrypted"
                        } else {
                            "room.statusNotEncrypted"
                        }),
                        cx,
                    ))
                    .when_some(alias, |this, alias| {
                        this.child(fact(t("dialog.roomAddress"), alias, cx))
                    })
                    .when_some(settings, |this, settings| {
                        this.child(fact(
                            t("room.joinRule"),
                            join_rule_label(settings.join_rule),
                            cx,
                        ))
                        .child(fact(
                            t("room.historyVisibility"),
                            history_label(settings.history_visibility),
                            cx,
                        ))
                    }),
            );

        let panel_link = |id: &'static str, panel: Panel, label: SharedString| {
            Button::new(id)
                .label(label)
                .on_click(move |_, _, cx| super::open(panel.clone(), cx))
        };
        let room = self.room_id.clone();
        view = view.child(
            h_flex()
                .flex_wrap()
                .gap_2()
                .child(panel_link(
                    "info-people",
                    Panel::People {
                        room_id: room.clone(),
                    },
                    t("room.people"),
                ))
                .child(panel_link(
                    "info-pinned",
                    Panel::Pinned {
                        room_id: room.clone(),
                    },
                    t("timeline.pinnedMessages"),
                ))
                .child(panel_link(
                    "info-files",
                    Panel::Files {
                        room_id: room.clone(),
                    },
                    t("files.title"),
                ))
                .child(panel_link(
                    "info-threads",
                    Panel::Threads { room_id: room },
                    t("threads.title"),
                )),
        );

        view = match settings {
            None => view.child(note(t("room.settingsLoading"), cx)),
            Some(_) => view
                .child(section(t("dialog.roomName"), cx).child(self.edit_row(
                    "save-name",
                    &self.name,
                    can_name,
                    busy,
                    t("room.saveName"),
                    RoomSettingChange::Name,
                    cx,
                )))
                .when(!is_dm, |this| {
                    this.child(section(t("room.topicLabel"), cx).child(self.edit_row(
                        "save-topic",
                        &self.topic,
                        can_topic,
                        busy,
                        t("room.saveTopic"),
                        RoomSettingChange::Topic,
                        cx,
                    )))
                })
                .when(can_name && has_avatar, |this| {
                    this.child(
                        section(t("room.avatar"), cx).child(
                            h_flex().justify_start().child(
                                Button::new("remove-avatar")
                                    .label("Remove picture")
                                    .disabled(busy)
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.change(RoomSettingChange::AvatarUrl(None), cx)
                                    })),
                            ),
                        ),
                    )
                })
                .when(
                    can_join
                        && settings.is_some_and(|s| {
                            JOIN_RULES.iter().any(|(rule, _)| *rule == s.join_rule)
                        }),
                    |this| {
                        let current = settings.map(|s| s.join_rule);
                        let index = JOIN_RULES.iter().position(|(r, _)| Some(*r) == current);
                        this.child(
                            section(t("room.joinRule"), cx).child(
                                RadioGroup::new("join-rule")
                                    .children(JOIN_RULES.map(|(_, id)| t(id)))
                                    .selected_index(index)
                                    .disabled(busy)
                                    .on_change(cx.listener(|this, index: &usize, _, cx| {
                                        this.change(
                                            RoomSettingChange::JoinRule(JOIN_RULES[*index].0),
                                            cx,
                                        )
                                    })),
                            ),
                        )
                    },
                )
                .when(can_name, |this| {
                    let current = settings.map(|s| s.history_visibility);
                    let index = HISTORY.iter().position(|(h, _)| Some(*h) == current);
                    this.child(
                        section(t("room.historyVisibility"), cx)
                            .child(
                                RadioGroup::new("history")
                                    .children(HISTORY.map(|(_, id)| t(id)))
                                    .selected_index(index)
                                    .disabled(busy)
                                    .on_change(cx.listener(|this, index: &usize, _, cx| {
                                        this.change(
                                            RoomSettingChange::HistoryVisibility(HISTORY[*index].0),
                                            cx,
                                        )
                                    })),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(muted)
                                    .child(t("room.historyNonRetroactive")),
                            ),
                    )
                })
                .when(failed, |this| {
                    this.child(problem(t("room.operationFailed"), cx))
                })
                .when(!can_name && !can_topic && !can_join, |this| {
                    this.child(
                        div()
                            .text_xs()
                            .text_color(muted)
                            .child(t("room.settingNoPermission")),
                    )
                }),
        };

        view = view.child(
            section(t("room.notifications"), cx).child(
                RadioGroup::new("notifications")
                    .children(NOTIFY.map(|(_, id)| t(id)))
                    .selected_index(NOTIFY.iter().position(|(m, _)| *m == mode))
                    .on_change(cx.listener(|this, index: &usize, _, cx| {
                        this.set_notifications(NOTIFY[*index].0, cx)
                    })),
            ),
        );

        if can_invite {
            view =
                view.child(
                    section(t("room.invitePeople"), cx)
                        .child(Input::new(&self.invitee))
                        .when_some(self.invite_error.clone(), |this, error| {
                            this.child(problem(error, cx))
                        })
                        .child(h_flex().justify_end().child(
                            Button::new("invite").label(t("action.invite")).on_click(
                                cx.listener(|this, _, window, cx| this.invite(window, cx)),
                            ),
                        )),
                );
        }

        let is_space = state.spaces.iter().any(|s| s.space_id == self.room_id);
        let target = if is_space {
            HistoryExportTarget::Space {
                space_id: self.room_id.clone(),
                name: name.clone(),
            }
        } else {
            HistoryExportTarget::Room {
                room_id: self.room_id.clone(),
                name: name.clone(),
                encrypted,
            }
        };
        let (title, hint) = if is_space {
            ("historyExport.spaceSection", "historyExport.spaceHint")
        } else {
            ("historyExport.section", "historyExport.hint")
        };
        let export_store = self.store.clone();
        view = view.child(
            section(t(title), cx)
                .child(
                    Button::new("history-export")
                        .icon(Icon::empty().path("icons/download.svg"))
                        .label(t("historyExport.open"))
                        .on_click(move |_, window, cx| {
                            open_history_export(export_store.clone(), target.clone(), window, cx)
                        }),
                )
                .child(
                    div()
                        .text_xs()
                        .text_color(cx.theme().muted_foreground)
                        .child(t(hint)),
                ),
        );

        let (leave_store, leave_room, leave_name) =
            (self.store.clone(), self.room_id.clone(), name);
        view.child(
            h_flex().justify_end().child(
                Button::new("leave")
                    .danger()
                    .label(t(if is_dm {
                        "room.leaveConfirmActionDm"
                    } else {
                        "room.leaveConfirmAction"
                    }))
                    .on_click(move |_, window, cx| {
                        confirm_leave(
                            leave_store.clone(),
                            leave_room.clone(),
                            leave_name.clone(),
                            window,
                            cx,
                        )
                    }),
            ),
        )
    }
}
