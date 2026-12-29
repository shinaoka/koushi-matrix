//! Room details in the right column: facts, links to the other panels,
//! notification mode, invite, leave, and the settings Core lets this user edit.

use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    base::TestTextExt as _,
    component::{
        ActiveTheme as _, Disableable as _, Icon,
        button::{Button, ButtonVariants as _},
        checkbox::Checkbox,
        h_flex,
        input::{Input, InputEvent, InputState},
        radio::RadioGroup,
        v_flex,
    },
    *,
};
use koushi_gpui_bridge::{
    protocol::{
        AppCommand, CoreCommand, CoreEvent, RequestId, RoomAccessDraftCommand, RoomCommand,
        RoomEvent,
    },
    state::{
        HistoryKeyRecoveryFailure, HistoryKeyRecoveryStatus, LocalIndexingOverride,
        LocalIndexingSource, RestrictedConditions, RoomAccessDraftScope, RoomAccessPolicy,
        RoomHistoryVisibility, RoomJoinRule, RoomManagementOperationKind,
        RoomManagementOperationState, RoomNotificationMode, RoomSettingChange,
        RoomSettingsSnapshot, confirmed_access_policy, effective_room_indexing_policy,
        indexing_override_for,
    },
};

use super::{Panel, ui::body};
use crate::ui::{fact, note, problem, section};
use crate::{
    avatar,
    i18n::{t, tf},
    picture::PictureEditor,
    settings::{HistoryExportTarget, open_history_export},
    sidebar::{confirm_leave, dispatch},
    store::{Store, StoreEvent},
};

/// Rules a person may pick here; a rule outside the list is shown, not edited.
const JOIN_RULES: [(RoomJoinRule, &str); 4] = [
    (RoomJoinRule::Public, "room.joinRulePublic"),
    (RoomJoinRule::Invite, "room.joinRuleInvite"),
    (RoomJoinRule::Knock, "room.joinRuleKnock"),
    (RoomJoinRule::Restricted, "room.accessChoiceSpaceMembers"),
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

pub fn room_type_label(is_dm: bool) -> SharedString {
    t(if is_dm {
        "room.directMessage"
    } else {
        "search.scopeRoom"
    })
}

pub fn has_return_to_invite(state: &koushi_gpui_bridge::state::AppState, room_id: &str) -> bool {
    state.invite_workflow.query.room_id.as_deref() == Some(room_id)
}

/// A text field that follows the homeserver value until the person edits it.
struct Synced {
    input: Entity<InputState>,
    /// The value Core last reported for the field.
    server: Option<String>,
}

type Confirmed = (RoomAccessPolicy, RoomHistoryVisibility);

/// Whether a draft no longer starts from what the room has: it was saved, or
/// somebody else changed the room.
fn outdated(before: Option<&Confirmed>, now: Option<&Confirmed>) -> bool {
    matches!((before, now), (Some(before), Some(now)) if before != now)
}

/// Discarding the outbound key: asked first, then Core's answer.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
enum Rotation {
    #[default]
    Idle,
    Confirm,
    Pending(RequestId),
    Done,
    Failed,
}

/// How a rotation reacts to an event of Core: its answer, or its failure.
fn rotation_after(rotation: Rotation, event: &StoreEvent) -> Rotation {
    let Rotation::Pending(request) = rotation else {
        return rotation;
    };
    match event {
        StoreEvent::Core(CoreEvent::Room(RoomEvent::OutboundSessionRotationForced {
            request_id,
            ..
        })) if *request_id == request => Rotation::Done,
        StoreEvent::Failed { request_id, .. } if *request_id == request => Rotation::Failed,
        _ => rotation,
    }
}

/// The Save of the join rule: absent while the policy is the one the room
/// has, else on only for a policy that may be sent.
pub fn access_save(
    policy: &RoomAccessPolicy,
    confirmed: &RoomAccessPolicy,
    busy: bool,
) -> Option<bool> {
    (policy != confirmed).then(|| policy.is_submittable() && !busy)
}

/// The command that sets this account's local indexing choice for a room or a
/// Space, or clears it with `None` so that it inherits again (#2780).
pub fn indexing_command(
    request_id: RequestId,
    room_id: String,
    preference: Option<LocalIndexingOverride>,
) -> CoreCommand {
    CoreCommand::App(AppCommand::SetRoomIndexingOverride {
        request_id,
        room_id,
        preference,
    })
}

/// The allowed rooms and spaces that are none of the user's own spaces.
fn unnamed<'a>(
    targets: &'a [String],
    state: &'a koushi_gpui_bridge::state::AppState,
) -> impl Iterator<Item = &'a str> {
    targets
        .iter()
        .filter(|id| !state.spaces.iter().any(|space| space.space_id == **id))
        .map(String::as_str)
}

fn history_key_failure(reason: HistoryKeyRecoveryFailure) -> &'static str {
    match reason {
        HistoryKeyRecoveryFailure::VerificationRequired => "historyKeys.verify",
        HistoryKeyRecoveryFailure::Network => "historyKeys.network",
        HistoryKeyRecoveryFailure::MembershipChanged => "historyKeys.membership",
        HistoryKeyRecoveryFailure::HistoryNotShared => "historyKeys.visibility",
        HistoryKeyRecoveryFailure::TooLarge => "historyKeys.limit",
        HistoryKeyRecoveryFailure::NoRecipients => "historyKeys.noRecipients",
        HistoryKeyRecoveryFailure::RateLimited => "historyKeys.rateLimit",
        HistoryKeyRecoveryFailure::Storage => "historyKeys.storage",
        HistoryKeyRecoveryFailure::InvalidResponse => "historyKeys.invalid",
    }
}

pub struct RoomInfoPanel {
    store: Entity<Store>,
    room_id: String,
    name: Synced,
    topic: Synced,
    invitee: Entity<InputState>,
    picture: Entity<PictureEditor>,
    invite_error: Option<SharedString>,
    rotation: Rotation,
    returning_to_invite: bool,
    /// Who may join and read as Core last had it: a draft made against
    /// anything else is given up.
    confirmed: Option<Confirmed>,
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

/// What the room has now, once Core has read it.
fn confirmed(store: &Entity<Store>, room_id: &str, cx: &App) -> Option<Confirmed> {
    store
        .read(cx)
        .state()
        .room_management
        .settings
        .as_ref()
        .filter(|settings| settings.room_id == room_id)
        .map(|settings| {
            (
                confirmed_access_policy(settings),
                settings.history_visibility,
            )
        })
}

/// Gives up the unsaved access and history choice of the room, if any.
fn reset_access(store: &Entity<Store>, room_id: &str, cx: &mut App) {
    let scope = RoomAccessDraftScope::Room {
        room_id: room_id.to_owned(),
    };
    dispatch(store, cx, "read the access settings", |request_id| {
        CoreCommand::Room(RoomCommand::SetRoomAccessDraft {
            request_id,
            command: RoomAccessDraftCommand::Reset { scope },
        })
    });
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
        let invitee = text_input(t("dialog.inviteSearch"), false, window, cx);
        let picture = cx.new(|cx| PictureEditor::new(store.clone(), room_id.clone(), cx));
        // A change that was not saved ends with the panel it was made in.
        reset_access(&store, &room_id, cx);
        let confirmed = confirmed(&store, &room_id, cx);
        let observe = cx.observe(&store, |this, store, cx| {
            let now = self::confirmed(&store, &this.room_id, cx);
            if outdated(this.confirmed.as_ref(), now.as_ref()) {
                reset_access(&store, &this.room_id, cx);
            }
            this.confirmed = now.or(this.confirmed.take());
            cx.notify();
        });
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
        let answers = cx.subscribe(&store, |this, _, event: &StoreEvent, cx| {
            let next = rotation_after(this.rotation, event);
            if next != this.rotation {
                this.rotation = next;
                cx.notify();
            }
        });
        let release = cx.on_release(|this, cx| {
            if !this.returning_to_invite
                && has_return_to_invite(this.store.read(cx).state(), &this.room_id)
            {
                dispatch(&this.store, cx, "close the invitation", |request_id| {
                    CoreCommand::App(AppCommand::CloseInviteWorkflow { request_id })
                });
            }
        });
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
            picture,
            invite_error: None,
            rotation: Rotation::Idle,
            returning_to_invite: false,
            confirmed,
            _subscriptions: [observe, typing, answers, release]
                .into_iter()
                .chain(edits)
                .collect(),
        }
    }

    fn return_to_invite(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.returning_to_invite = true;
        let room_id = self.room_id.clone();
        dispatch(&self.store, cx, "load the room details", |request_id| {
            CoreCommand::Room(RoomCommand::LoadRoomSettings {
                request_id,
                room_id,
            })
        });
        super::close(cx);
        super::people::open_invite(self.store.clone(), self.room_id.clone(), window, cx);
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

    fn draft_command(&self, command: RoomAccessDraftCommand, cx: &mut Context<Self>) {
        dispatch(
            &self.store,
            cx,
            "change the access settings",
            |request_id| {
                CoreCommand::Room(RoomCommand::SetRoomAccessDraft {
                    request_id,
                    command,
                })
            },
        );
    }

    /// Who can join. The draft is Core's; a restricted room keeps its
    /// allowed spaces unless the person edits them here.
    fn access_section(
        &self,
        state: &koushi_gpui_bridge::state::AppState,
        settings: &RoomSettingsSnapshot,
        can_edit: bool,
        busy: bool,
        cx: &mut Context<Self>,
    ) -> Div {
        let scope = RoomAccessDraftScope::Room {
            room_id: self.room_id.clone(),
        };
        let draft = state
            .room_management
            .draft
            .as_ref()
            .filter(|draft| draft.scope == scope);
        let access = &settings.access;
        let confirmed = confirmed_access_policy(settings);
        let selected = draft
            .and_then(|draft| draft.rule)
            .or(access.join_rule)
            .unwrap_or(settings.join_rule);
        let targets: Vec<String> = match draft {
            Some(draft) if draft.rule.is_some() || !draft.allow_targets.is_empty() => {
                draft.allow_targets.clone()
            }
            _ => confirmed.allow_targets.clone(),
        };
        let policy = RoomAccessPolicy::new(
            selected,
            if selected == RoomJoinRule::Restricted {
                targets.clone()
            } else {
                Vec::new()
            },
        );
        // A rule this app cannot rewrite faithfully is shown, never replaced.
        let rejection = match (access.join_rule, access.restricted) {
            (None, _) => Some("room.accessUnavailableNotInspected"),
            (
                Some(RoomJoinRule::Restricted | RoomJoinRule::KnockRestricted),
                Some(
                    RestrictedConditions::MembershipPlusUnsupported
                    | RestrictedConditions::UnsupportedOnly,
                ),
            ) => Some("room.accessUnavailableUnsupported"),
            (
                Some(RoomJoinRule::Restricted | RoomJoinRule::KnockRestricted),
                Some(RestrictedConditions::NotInspected) | None,
            ) => Some("room.accessUnavailableNotInspected"),
            _ => None,
        };
        let listed = JOIN_RULES.iter().position(|(rule, _)| *rule == selected);
        let muted = cx.theme().muted_foreground;
        let mut section = section(t("room.joinRule"), cx);
        let Some(index) = listed else {
            return section
                .child(fact(t("room.joinRule"), join_rule_label(selected), cx))
                .child(note(t("room.accessUnavailableNotSettable"), cx));
        };
        if !can_edit && rejection.is_none() && selected != RoomJoinRule::Restricted {
            // The facts above say it already.
            return div();
        }
        if !can_edit || rejection.is_some() {
            section = section.child(fact(t("room.joinRule"), join_rule_label(selected), cx));
            if let Some(reason) = rejection {
                section = section.child(note(t(reason), cx));
            }
            if selected == RoomJoinRule::Restricted {
                for space in state
                    .spaces
                    .iter()
                    .filter(|s| targets.contains(&s.space_id))
                {
                    section =
                        section.child(div().truncate().text_sm().child(space.display_name.clone()));
                }
                section = section.children(
                    unnamed(&targets, state)
                        .map(|target| div().truncate().text_sm().child(target.to_owned())),
                );
            }
            return section;
        }
        section = section.child(
            RadioGroup::new("join-rule")
                .children(JOIN_RULES.map(|(_, id)| t(id)))
                .selected_index(Some(index))
                .disabled(busy)
                .on_change(cx.listener({
                    let scope = scope.clone();
                    move |this, index: &usize, _, cx| {
                        this.draft_command(
                            RoomAccessDraftCommand::Rule {
                                scope: scope.clone(),
                                rule: Some(JOIN_RULES[*index].0),
                            },
                            cx,
                        )
                    }
                })),
        );
        if selected == RoomJoinRule::Restricted {
            section = section.child(
                div()
                    .text_xs()
                    .text_color(muted)
                    .child(t("room.accessAllowTargetsHint")),
            );
            if state.spaces.is_empty() {
                section = section.child(note(t("room.accessNoJoinedSpaces"), cx));
            }
            for (i, space) in state.spaces.iter().enumerate() {
                let (scope, target) = (scope.clone(), space.space_id.clone());
                section = section.child(
                    Checkbox::new(("allow-space", i))
                        .checked(targets.contains(&space.space_id))
                        .label(space.display_name.clone())
                        .disabled(busy)
                        .on_click(cx.listener(move |this, checked: &bool, _, cx| {
                            this.draft_command(
                                RoomAccessDraftCommand::ToggleAllowTarget {
                                    scope: scope.clone(),
                                    target: target.clone(),
                                    selected: *checked,
                                },
                                cx,
                            )
                        })),
                );
            }
        }
        // Kept as they are: this app cannot name them, but they let people in.
        if selected == RoomJoinRule::Restricted {
            section = section.children(unnamed(&targets, state).enumerate().map(|(i, target)| {
                Checkbox::new(("allow-other", i))
                    .checked(true)
                    .disabled(true)
                    .label(target.to_owned())
            }));
        }
        if let Some(save) = access_save(&policy, &confirmed, busy) {
            let reset = scope.clone();
            section = section.child(
                h_flex()
                    .gap_2()
                    .justify_end()
                    .child(
                        Button::new("cancel-join-rule")
                            .label(t("action.cancel"))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.draft_command(
                                    RoomAccessDraftCommand::Open {
                                        scope: reset.clone(),
                                        create: None,
                                    },
                                    cx,
                                )
                            })),
                    )
                    .child(
                        Button::new("save-join-rule")
                            .primary()
                            .label(t("room.saveJoinRule"))
                            .disabled(!save)
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.change(RoomSettingChange::AccessPolicy(policy.clone()), cx)
                            })),
                    ),
            );
        }
        section
    }

    fn rotate(&mut self, cx: &mut Context<Self>) {
        let room_id = self.room_id.clone();
        let request = self.store.update(cx, |store, _| {
            // Not watched: the panel shows this failure itself.
            store.bridge().send(|request_id| {
                CoreCommand::Room(RoomCommand::ForceRotateOutboundSession {
                    request_id,
                    room_id,
                })
            })
        });
        self.rotation = Rotation::Pending(request);
        cx.notify();
    }

    fn repair(&self, cx: &mut Context<Self>) {
        let room_id = self.room_id.clone();
        dispatch(&self.store, cx, "repair the timeline", |request_id| {
            CoreCommand::App(AppCommand::RepairRoomTimeline {
                request_id,
                room_id,
            })
        });
    }

    fn request_keys(&self, cx: &mut Context<Self>) {
        let room_id = self.room_id.clone();
        dispatch(&self.store, cx, "request the keys", |request_id| {
            CoreCommand::Room(RoomCommand::RequestHistoryKeys {
                request_id,
                room_id,
                force_all: true,
            })
        });
    }

    fn set_url_previews(&self, enabled: bool, cx: &mut App) {
        let room_id = self.room_id.clone();
        dispatch(&self.store, cx, "change link previews", |request_id| {
            CoreCommand::App(AppCommand::SetRoomUrlPreviewOverride {
                request_id,
                room_id,
                enabled,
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

    /// #2780: set or clear this room's local search-indexing choice.
    fn set_indexing(&self, preference: Option<LocalIndexingOverride>, cx: &mut App) {
        let room_id = self.room_id.clone();
        dispatch(
            &self.store,
            cx,
            "change message search indexing",
            |request_id| indexing_command(request_id, room_id, preference),
        );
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
                    .child(fact(t("room.type"), room_type_label(is_dm), cx))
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
                .child(self.picture.clone())
                .when_some(settings, |this, settings| {
                    this.child(self.access_section(&state, settings, can_join, busy, cx))
                })
                .when(can_name, |this| {
                    let current = settings.map(|s| s.history_visibility);
                    let scope = RoomAccessDraftScope::Room {
                        room_id: self.room_id.clone(),
                    };
                    // Who can read cannot be taken back, so it waits for Save.
                    let chosen = state
                        .room_management
                        .draft
                        .as_ref()
                        .filter(|draft| draft.scope == scope)
                        .and_then(|draft| draft.history)
                        .filter(|chosen| Some(*chosen) != current);
                    let shown = chosen.or(current);
                    let index = HISTORY.iter().position(|(h, _)| Some(*h) == shown);
                    let choose = |history| RoomAccessDraftCommand::History {
                        scope: scope.clone(),
                        history,
                    };
                    let choices = HISTORY.map(|(history, _)| choose(Some(history)));
                    let cancel = choose(None);
                    this.child(
                        section(t("room.historyVisibility"), cx)
                            .child(
                                RadioGroup::new("history")
                                    .children(HISTORY.map(|(_, id)| t(id)))
                                    .selected_index(index)
                                    .disabled(busy)
                                    .on_change(cx.listener(move |this, index: &usize, _, cx| {
                                        this.draft_command(choices[*index].clone(), cx)
                                    })),
                            )
                            .when_some(chosen, |this, history| {
                                this.child(
                                    h_flex()
                                        .gap_2()
                                        .justify_end()
                                        .child(
                                            Button::new("cancel-history")
                                                .label(t("action.cancel"))
                                                .on_click(cx.listener(move |this, _, _, cx| {
                                                    this.draft_command(cancel.clone(), cx)
                                                })),
                                        )
                                        .child(
                                            Button::new("save-history")
                                                .primary()
                                                .label(t("room.saveHistoryVisibility"))
                                                .disabled(busy)
                                                .on_click(cx.listener(move |this, _, _, cx| {
                                                    this.change(
                                                        RoomSettingChange::HistoryVisibility(
                                                            history,
                                                        ),
                                                        cx,
                                                    )
                                                })),
                                        ),
                                )
                            })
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
                })
                .when(has_return_to_invite(&state, &self.room_id), |this| {
                    let label = t("room.returnToInvite");
                    this.child(
                        h_flex().child(
                            div()
                                .child(
                                    Button::new("return-to-invite")
                                        .label(label.clone())
                                        .on_click(cx.listener(|this, _, window, cx| {
                                            this.return_to_invite(window, cx);
                                        })),
                                )
                                .test_text(label),
                        ),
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

        // #2780: local message-indexing policy, effective state and source.
        let indexing_pref = indexing_override_for(&state, &self.room_id);
        let indexing_effective = effective_room_indexing_policy(&state, &self.room_id);
        let indexing_choices = [
            None,
            Some(LocalIndexingOverride::Allow),
            Some(LocalIndexingOverride::Disable),
        ];
        let indexing_selected = indexing_choices
            .iter()
            .position(|choice| *choice == indexing_pref)
            .unwrap_or(0);
        let indexing_effective_text = t(if indexing_effective.enabled {
            "indexing.effectiveEnabled"
        } else {
            "indexing.effectiveDisabled"
        });
        let indexing_source_text = match &indexing_effective.source {
            LocalIndexingSource::Space { space_id } => {
                let name = state
                    .spaces
                    .iter()
                    .find(|space| space.space_id == *space_id)
                    .map(|space| space.display_name.clone())
                    .unwrap_or_else(|| space_id.clone());
                tf("indexing.inheritedFromSpace", &[("space", &name)])
            }
            LocalIndexingSource::Room => t("indexing.explicitRoom"),
            LocalIndexingSource::AccountDefault => t("indexing.accountDefault"),
        };
        let this = cx.weak_entity();
        view = view.child(
            section(t("indexing.roomSection"), cx)
                .child(fact(
                    t("indexing.effectiveState"),
                    indexing_effective_text,
                    cx,
                ))
                .child(
                    div()
                        .text_xs()
                        .text_color(muted)
                        .child(indexing_source_text.clone())
                        .test_text(indexing_source_text),
                )
                .child(
                    RadioGroup::new("room-indexing")
                        .children([
                            t("indexing.inherit"),
                            t("indexing.allow"),
                            t("indexing.disable"),
                        ])
                        .selected_index(Some(indexing_selected))
                        .on_change(move |index: &usize, _, cx| {
                            let _ = this.update(cx, |this, cx| {
                                this.set_indexing(indexing_choices[*index], cx)
                            });
                        }),
                )
                .child(
                    div()
                        .text_xs()
                        .text_color(muted)
                        .child(t("indexing.roomHelp"))
                        .test_text(t("indexing.roomHelp")),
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

        let parents: Vec<(String, String)> = summary
            .map(|room| {
                state
                    .spaces
                    .iter()
                    .filter(|space| room.parent_space_ids.contains(&space.space_id))
                    .map(|space| (space.display_name.clone(), space.space_id.clone()))
                    .collect()
            })
            .unwrap_or_default();
        view = view.child(
            section(t("room.spaces"), cx)
                .children(parents.iter().map(|(name, id)| {
                    v_flex()
                        .child(div().truncate().text_sm().child(name.clone()))
                        .child(
                            div()
                                .truncate()
                                .text_xs()
                                .text_color(muted)
                                .child(id.clone()),
                        )
                }))
                .when(parents.is_empty(), |this| {
                    this.child(div().text_sm().text_color(muted).child(t("room.noSpaces")))
                }),
        );

        view = view.child(
            section(t("room.roomSettings"), cx)
                .child(fact(t("room.timeline"), t("room.subscribed"), cx))
                .child(fact(
                    t("room.searchIndex"),
                    t("room.exactVerifiedResults"),
                    cx,
                ))
                .child(fact(
                    t("room.dmList"),
                    t(if is_dm {
                        "room.globalDmList"
                    } else {
                        "room.roomScoped"
                    }),
                    cx,
                )),
        );

        let display = &state.settings.values.display;
        let global = if encrypted {
            display.encrypted_url_previews_enabled
        } else {
            display.url_previews_enabled
        };
        let previews = state
            .link_preview_settings
            .room_overrides
            .get(&self.room_id)
            .copied()
            .unwrap_or(global);
        let this = cx.weak_entity();
        view = view.child(
            section(t("settings.urlPreviews"), cx)
                .child(crate::settings::ui::switch_card(
                    "room-url-previews",
                    Some("icons/link.svg"),
                    t("settings.urlPreviewsEnabledForRoom"),
                    None,
                    previews,
                    false,
                    move |enabled, _, cx| {
                        let _ = this.update(cx, |this, cx| this.set_url_previews(enabled, cx));
                    },
                    cx,
                ))
                .when(encrypted, |this| {
                    this.child(
                        div()
                            .text_xs()
                            .text_color(muted)
                            .child(t("settings.urlPreviewsEncryptedNotice")),
                    )
                }),
        );

        let allowed = |yes: bool| {
            t(if yes {
                "settings.current"
            } else {
                "auth.notChecked"
            })
        };
        view = view.child(
            section(t("room.rolePermissions"), cx)
                .child(fact(
                    t("room.editSettings"),
                    allowed(can(|p| p.can_edit_settings)),
                    cx,
                ))
                .child(fact(
                    t("room.editRoles"),
                    allowed(can(|p| p.can_edit_roles)),
                    cx,
                ))
                .child(fact(t("room.kick"), allowed(can(|p| p.can_kick)), cx))
                .child(fact(t("room.ban"), allowed(can(|p| p.can_ban)), cx))
                .child(fact(t("room.unban"), allowed(can(|p| p.can_unban)), cx)),
        );

        if encrypted {
            let status = state
                .room_management
                .history_keys
                .get(&self.room_id)
                .map(|keys| keys.status.clone())
                .unwrap_or_default();
            let sending = matches!(status, HistoryKeyRecoveryStatus::Sending);
            let requested = matches!(
                status,
                HistoryKeyRecoveryStatus::Requested { .. }
                    | HistoryKeyRecoveryStatus::Partial { .. }
            );
            let failure = match &status {
                HistoryKeyRecoveryStatus::Failed { reason }
                | HistoryKeyRecoveryStatus::Partial { reason, .. } => Some(*reason),
                _ => None,
            };
            view = view.child(
                section(t("historyKeys.troubleshooting"), cx)
                    .child(
                        div()
                            .text_xs()
                            .text_color(muted)
                            .child(t("historyKeys.warning")),
                    )
                    .when(requested, |this| {
                        this.child(div().text_sm().child(t("historyKeys.requested")))
                    })
                    .child(
                        h_flex().child(
                            Button::new("request-history-keys")
                                .label(t(if sending {
                                    "historyKeys.sending"
                                } else {
                                    "historyKeys.requestAll"
                                }))
                                .disabled(sending)
                                .on_click(cx.listener(|this, _, _, cx| this.request_keys(cx))),
                        ),
                    )
                    .when_some(failure, |this, reason| {
                        this.child(problem(t(history_key_failure(reason)), cx))
                    })
                    .child(
                        div()
                            .text_xs()
                            .text_color(muted)
                            .child(t("historyKeys.explanation")),
                    ),
            );
        }

        view = view.child(
            section(t("room.repair"), cx)
                .child(
                    h_flex().child(
                        Button::new("repair-timeline")
                            .label(t("room.repairTimeline"))
                            .on_click(cx.listener(|this, _, _, cx| this.repair(cx))),
                    ),
                )
                .child(
                    div()
                        .text_xs()
                        .text_color(muted)
                        .child(t("room.repairTimelineHint")),
                ),
        );

        if encrypted {
            let rotation = self.rotation;
            let pending = matches!(rotation, Rotation::Pending(_));
            view = view.child(
                section(t("room.encryptionDebugging"), cx)
                    .child(
                        h_flex().child(
                            Button::new("rotate-key")
                                .label(t("room.forceEncryptionKeyRotation"))
                                .disabled(pending)
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.rotation = Rotation::Confirm;
                                    cx.notify();
                                })),
                        ),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(muted)
                            .child(t("room.forceEncryptionKeyRotationHint")),
                    )
                    .when(rotation == Rotation::Confirm, |this| {
                        this.child(
                            div()
                                .text_sm()
                                .child(t("room.forceEncryptionKeyRotationConfirm")),
                        )
                        .child(
                            h_flex()
                                .flex_wrap()
                                .gap_2()
                                .child(
                                    Button::new("rotate-confirm")
                                        .danger()
                                        .label(t("room.confirmRotation"))
                                        .on_click(cx.listener(|this, _, _, cx| this.rotate(cx))),
                                )
                                .child(
                                    Button::new("rotate-cancel")
                                        .label(t("action.cancel"))
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.rotation = Rotation::Idle;
                                            cx.notify();
                                        })),
                                ),
                        )
                    })
                    .when(rotation == Rotation::Done, |this| {
                        this.child(div().text_sm().child(t("room.rotationDiscardCompleted")))
                    })
                    .when(rotation == Rotation::Failed, |this| {
                        this.child(problem(t("room.rotationDiscardFailed"), cx))
                    }),
            );
        }

        let target = HistoryExportTarget::Room {
            room_id: self.room_id.clone(),
            name: name.clone(),
            encrypted,
        };
        let (title, hint) = ("historyExport.section", "historyExport.hint");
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

#[cfg(test)]
mod tests {
    use super::*;

    fn event(request_id: RequestId) -> StoreEvent {
        StoreEvent::Core(CoreEvent::Room(RoomEvent::OutboundSessionRotationForced {
            request_id,
            room_id: "!room:example.invalid".into(),
        }))
    }

    fn id(sequence: u64) -> RequestId {
        RequestId {
            connection_id: koushi_gpui_bridge::protocol::RuntimeConnectionId(1),
            sequence,
        }
    }

    #[core::prelude::v1::test]
    fn a_draft_ends_when_the_room_changes_under_it() {
        let had = |rule, history| Some((RoomAccessPolicy::new(rule, Vec::new()), history));
        let invite = had(RoomJoinRule::Invite, RoomHistoryVisibility::Shared);
        let public = had(RoomJoinRule::Public, RoomHistoryVisibility::Shared);
        let joined = had(RoomJoinRule::Invite, RoomHistoryVisibility::Joined);
        assert!(outdated(invite.as_ref(), public.as_ref()));
        assert!(outdated(invite.as_ref(), joined.as_ref()));
        assert!(!outdated(invite.as_ref(), invite.as_ref()));
        // Read for the first time, or while it is read again.
        assert!(!outdated(None, public.as_ref()));
        assert!(!outdated(invite.as_ref(), None));
    }

    #[core::prelude::v1::test]
    fn an_indexing_choice_names_its_room_and_none_inherits() {
        for preference in [
            None,
            Some(LocalIndexingOverride::Allow),
            Some(LocalIndexingOverride::Disable),
        ] {
            let CoreCommand::App(AppCommand::SetRoomIndexingOverride {
                request_id,
                room_id,
                preference: sent,
            }) = indexing_command(id(4), "!room:example.invalid".into(), preference)
            else {
                panic!("another command");
            };
            assert_eq!(request_id, id(4));
            assert_eq!(room_id, "!room:example.invalid");
            assert_eq!(sent, preference);
        }
    }

    #[core::prelude::v1::test]
    fn a_rotation_waits_for_its_own_answer() {
        let pending = Rotation::Pending(id(2));
        assert_eq!(rotation_after(pending, &event(id(2))), Rotation::Done);
        assert_eq!(rotation_after(pending, &event(id(3))), pending);
        let failed = StoreEvent::Failed {
            request_id: id(2),
            failure: koushi_gpui_bridge::protocol::CoreFailure::SessionRequired,
        };
        assert_eq!(rotation_after(pending, &failed), Rotation::Failed);
        // Nothing asked, nothing answered.
        assert_eq!(
            rotation_after(Rotation::Confirm, &event(id(2))),
            Rotation::Confirm
        );
    }

    #[core::prelude::v1::test]
    fn room_info_area5_texts_exist_in_every_catalogue() {
        for id in [
            "room.directMessage",
            "room.dmList",
            "room.exactVerifiedResults",
            "room.globalDmList",
            "room.returnToInvite",
            "room.roomScoped",
            "room.roomSettings",
            "room.searchIndex",
            "room.subscribed",
            "room.timeline",
            "room.type",
            "search.scopeRoom",
        ] {
            crate::i18n::assert_in_every_catalogue(id);
        }
    }

    #[core::prelude::v1::test]
    fn return_to_invite_matches_only_the_active_invite_room() {
        let mut state = koushi_gpui_bridge::state::AppState::default();
        assert!(!has_return_to_invite(&state, "!room:example.invalid"));
        state.invite_workflow.query.room_id = Some("!room:example.invalid".into());
        assert!(has_return_to_invite(&state, "!room:example.invalid"));
        assert!(!has_return_to_invite(&state, "!other:example.invalid"));
    }
}
