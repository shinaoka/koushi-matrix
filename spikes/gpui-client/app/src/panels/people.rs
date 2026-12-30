//! Members of a room: a virtualised list with search, join requests and an
//! invite dialog with user search.

use std::sync::Arc;

use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    base::TestTextExt as _,
    component::{
        ActiveTheme as _, Disableable as _, Icon, Sizable as _, WindowExt as _,
        button::{Button, ButtonVariants as _},
        h_flex,
        input::{Input, InputEvent, InputState},
        radio::RadioGroup,
        scroll::ScrollableElement as _,
        v_flex,
    },
    *,
};
use koushi_gpui_bridge::{
    protocol::{AppCommand, CoreCommand, RoomCommand},
    state::{
        AppState, InviteDestinationKind, InviteHistoryReadiness, InviteOperationState,
        InviteScopeSelection, InviteTargetCandidate, InviteTargetCandidateStatus,
        InviteWorkflowState, RoomHistoryVisibility, RoomMemberMembership, RoomMemberRole,
        RoomMemberSummary, RoomModerationAction, SessionState, normalize_cjk_search_text,
    },
};

use super::Panel;
use crate::ui::{list_row, note, problem};
use crate::{
    avatar,
    i18n::{t, tf},
    sidebar::dispatch,
    store::Store,
};

/// `@local:server` with no whitespace.
pub fn valid_user_id(text: &str) -> bool {
    text.strip_prefix('@')
        .and_then(|rest| rest.split_once(':'))
        .is_some_and(|(local, server)| {
            !local.is_empty() && !server.is_empty() && !text.contains(char::is_whitespace)
        })
}

pub fn role_label(role: RoomMemberRole) -> SharedString {
    t(match role {
        RoomMemberRole::Creator => "room.roleCreator",
        RoomMemberRole::Administrator => "room.roleAdministrator",
        RoomMemberRole::Moderator => "room.roleModerator",
        RoomMemberRole::User => "room.roleUser",
    })
}

pub fn membership_label(membership: RoomMemberMembership) -> SharedString {
    t(match membership {
        RoomMemberMembership::Joined => "people.membershipJoined",
        RoomMemberMembership::Invited => "people.membershipInvited",
        RoomMemberMembership::Knocked => "people.membershipKnocked",
        RoomMemberMembership::Unknown => "people.membershipUnknown",
    })
}

pub fn own_user_id(state: &AppState) -> Option<&str> {
    match &state.session {
        SessionState::Ready(info) | SessionState::Locked(info) => Some(info.user_id.as_str()),
        _ => None,
    }
}

/// Indices of the members that match `query` (name, original name or id),
/// in Core's order. Join requests are listed separately.
pub fn matching(members: &[RoomMemberSummary], query: &str) -> Vec<usize> {
    let needle = normalize_cjk_search_text(query.trim());
    members
        .iter()
        .enumerate()
        .filter(|(_, m)| m.membership != RoomMemberMembership::Knocked)
        .filter(|(_, m)| {
            needle.is_empty()
                || normalize_cjk_search_text(&m.display_label).contains(&needle)
                || normalize_cjk_search_text(&m.original_display_label).contains(&needle)
                || normalize_cjk_search_text(&m.user_id).contains(&needle)
        })
        .map(|(index, _)| index)
        .collect()
}

const ROW_HEIGHT: f32 = 3.25;

pub struct PeoplePanel {
    store: Entity<Store>,
    room_id: String,
    search: Entity<InputState>,
    scroll: UniformListScrollHandle,
    /// The snapshot the list was last laid out from, and the members shown.
    state: Arc<AppState>,
    shown: Vec<usize>,
    _subscriptions: Vec<Subscription>,
}

impl PeoplePanel {
    pub fn new(
        store: Entity<Store>,
        room_id: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let load = room_id.clone();
        dispatch(&store, cx, "load the members", |request_id| {
            CoreCommand::Room(RoomCommand::LoadRoomSettings {
                request_id,
                room_id: load,
            })
        });
        let search = crate::ui::text_input("people.searchMembers", window, cx);
        let observe = cx.observe(&store, |_, _, cx| cx.notify());
        let typing = cx.subscribe(&search, |_, _, event, cx| {
            if matches!(event, InputEvent::Change) {
                cx.notify();
            }
        });
        let state = store.read(cx).state().clone();
        Self {
            store,
            room_id,
            search,
            scroll: UniformListScrollHandle::new(),
            state,
            shown: Vec::new(),
            _subscriptions: vec![observe, typing],
        }
    }

    fn members(&self) -> &[RoomMemberSummary] {
        self.state
            .room_management
            .settings
            .as_ref()
            .filter(|settings| settings.room_id == self.room_id)
            .map(|settings| settings.members.as_slice())
            .unwrap_or_default()
    }

    fn row(&self, index: usize, cx: &mut Context<Self>) -> AnyElement {
        let Some(member) = self.shown.get(index).and_then(|i| self.members().get(*i)) else {
            return div().into_any_element();
        };
        let me = own_user_id(&self.state) == Some(member.user_id.as_str());
        let picture = avatar::user_avatar(&self.state, &member.user_id);
        let name = member.display_label.clone();
        let user_id = member.user_id.clone();
        let (room_id, dm_user) = (self.room_id.clone(), member.user_id.clone());
        let dm_name = name.to_string();
        let store = self.store.clone();
        let muted = cx.theme().muted_foreground;
        list_row(
            SharedString::from(format!("member-{}", member.user_id)),
            false,
            cx,
        )
        .h(rems(ROW_HEIGHT))
        .px_3()
        .gap_3()
        .on_click(move |_, _, cx| {
            super::open(
                Panel::Member {
                    room_id: room_id.clone(),
                    user_id: user_id.clone(),
                },
                cx,
            )
        })
        .child(avatar::avatar(
            &store,
            picture.as_ref(),
            &name,
            &member.user_id,
            32.,
            cx,
        ))
        .child(
            v_flex()
                .flex_1()
                .min_w_0()
                .child(
                    h_flex()
                        .gap_2()
                        .child(div().truncate().text_sm().child(name))
                        .when(me, |this| {
                            this.child(
                                div()
                                    .flex_none()
                                    .text_xs()
                                    .text_color(muted)
                                    .child(t("people.you")),
                            )
                        }),
                )
                .child(div().truncate().text_xs().text_color(muted).child(format!(
                    "{} · {}",
                    membership_label(member.membership),
                    role_label(member.role)
                ))),
        )
        .when(!me, |this| {
            this.child(
                Button::new(SharedString::from(format!("dm-{dm_user}")))
                    .ghost()
                    .small()
                    .icon(gpui_kit::component::Icon::empty().path("icons/message-square.svg"))
                    .tooltip(t("people.sendMessage"))
                    .on_click(move |_, _, cx| {
                        crate::direct_message::start(&store, dm_user.clone(), dm_name.clone(), cx);
                    }),
            )
        })
        .into_any_element()
    }

    fn resolve_knock(&self, user_id: String, accept: bool, cx: &mut Context<Self>) {
        let room_id = self.room_id.clone();
        if accept {
            dispatch(&self.store, cx, "accept the request", |request_id| {
                CoreCommand::Room(RoomCommand::InviteUser {
                    request_id,
                    room_id,
                    user_id,
                })
            });
        } else {
            dispatch(&self.store, cx, "decline the request", |request_id| {
                CoreCommand::Room(RoomCommand::ModerateRoomMember {
                    request_id,
                    room_id,
                    target_user_id: user_id,
                    action: RoomModerationAction::Kick,
                    reason: None,
                })
            });
        }
    }
}

impl Render for PeoplePanel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.state = self.store.read(cx).state().clone();
        let query = self.search.read(cx).value().to_string();
        self.shown = matching(self.members(), &query);
        let settings = self
            .state
            .room_management
            .settings
            .as_ref()
            .filter(|settings| settings.room_id == self.room_id);
        let loading = settings.is_none();
        let (can_invite, can_accept, can_decline) = settings
            .map(|s| {
                (
                    s.permissions.can_invite,
                    s.permissions.can_invite,
                    s.permissions.can_kick,
                )
            })
            .unwrap_or_default();
        let knocks: Vec<(String, String)> = self
            .members()
            .iter()
            .filter(|m| m.membership == RoomMemberMembership::Knocked)
            .map(|m| (m.user_id.clone(), m.display_label.clone()))
            .collect();
        let total = self.shown.len();
        let muted = cx.theme().muted_foreground;
        let (store, room_id) = (self.store.clone(), self.room_id.clone());

        v_flex()
            .size_full()
            .min_w_0()
            .child(
                v_flex()
                    .p_3()
                    .gap_2()
                    .when(can_invite, |this| {
                        this.child(
                            Button::new("people-invite")
                                .w_full()
                                .icon(Icon::empty().path("icons/user-plus.svg"))
                                .label(t("room.invitePeople"))
                                .on_click(move |_, window, cx| {
                                    open_invite(store.clone(), room_id.clone(), window, cx)
                                }),
                        )
                    })
                    .child(Input::new(&self.search)),
            )
            .when(!knocks.is_empty(), |this| {
                this.child(
                    v_flex()
                        .px_3()
                        .pb_2()
                        .gap_1()
                        .child(
                            div()
                                .text_xs()
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(muted)
                                .child(t("people.knockRequests")),
                        )
                        .child(
                            v_flex()
                                .w_full()
                                .max_h(rems(12.))
                                .overflow_y_scrollbar()
                                .id("people-knocks")
                                .gap_1()
                                .children(knocks.into_iter().map(|(user_id, label)| {
                                    let (accept, decline) = (user_id.clone(), user_id.clone());
                                    h_flex()
                                        .gap_2()
                                        .items_center()
                                        .child(
                                            div()
                                                .flex_1()
                                                .min_w_0()
                                                .truncate()
                                                .text_sm()
                                                .child(label),
                                        )
                                        .child(
                                            Button::new(SharedString::from(format!(
                                                "accept-{user_id}"
                                            )))
                                            .small()
                                            .label(t("people.knockAccept"))
                                            .disabled(!can_accept)
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                this.resolve_knock(accept.clone(), true, cx)
                                            })),
                                        )
                                        .child(
                                            Button::new(SharedString::from(format!(
                                                "decline-{user_id}"
                                            )))
                                            .small()
                                            .label(t("people.knockDecline"))
                                            .disabled(!can_decline)
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                this.resolve_knock(decline.clone(), false, cx)
                                            })),
                                        )
                                })),
                        ),
                )
            })
            .child(if loading {
                note(t("room.settingsLoading"), cx).into_any_element()
            } else if total == 0 {
                note(t("people.noSearchResults"), cx).into_any_element()
            } else {
                div()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .child(
                        uniform_list(
                            "member-list",
                            total,
                            cx.processor(|this, range: std::ops::Range<usize>, _, cx| {
                                range.map(|ix| this.row(ix, cx)).collect::<Vec<_>>()
                            }),
                        )
                        .track_scroll(&self.scroll)
                        .size_full(),
                    )
                    .vertical_scrollbar(&self.scroll)
                    .into_any_element()
            })
    }
}

/// The invite dialog: search people, pick some, send.
pub fn open_invite(store: Entity<Store>, room_id: String, window: &mut Window, cx: &mut App) {
    open_invite_with_resume(store, room_id, false, window, cx);
}

/// Re-opens the invite dialog for a workflow that was kept open while viewing
/// Room Info, preserving its search text.
pub(crate) fn open_invite_resuming(
    store: Entity<Store>,
    room_id: String,
    window: &mut Window,
    cx: &mut App,
) {
    open_invite_with_resume(store, room_id, true, window, cx);
}

pub(crate) fn open_invite_with_resume(
    store: Entity<Store>,
    room_id: String,
    resume: bool,
    window: &mut Window,
    cx: &mut App,
) {
    let name = store
        .read(cx)
        .state()
        .rooms
        .iter()
        .find(|room| room.room_id == room_id)
        .map(|room| room.display_label.to_string())
        .unwrap_or_default();
    let view = cx.new(|cx| InviteDialog::new(store, room_id, resume, window, cx));
    window.open_dialog(cx, move |dialog, _, _| {
        let title = tf("dialog.invitePeopleTitle", &[("name", name.as_str())]);
        dialog
            .title(title)
            .w(px(460.))
            .on_ok(|_, _, _| false)
            .child(view.clone())
    });
}

struct InviteDialog {
    store: Entity<Store>,
    room_id: String,
    search: Entity<InputState>,
    focus_pending: bool,
    keep_workflow_open: bool,
    debounce: Option<Task<()>>,
    _subscriptions: Vec<Subscription>,
}

/// The choice made, else Core's default for this destination.
fn selected_scope(workflow: &InviteWorkflowState) -> InviteScopeSelection {
    workflow
        .selected_scope
        .clone()
        .or_else(|| {
            workflow
                .scope_plan
                .as_ref()
                .map(|p| p.default_scope.clone())
        })
        .unwrap_or(InviteScopeSelection::RoomOnly)
}

/// The note on what the invited person can read.
fn history_note(visibility: RoomHistoryVisibility) -> &'static str {
    match visibility {
        RoomHistoryVisibility::Shared | RoomHistoryVisibility::WorldReadable => {
            "dialog.inviteHistoryShared"
        }
        RoomHistoryVisibility::Invited => "dialog.inviteHistoryInvited",
        RoomHistoryVisibility::Joined => "dialog.inviteHistoryJoined",
    }
}

fn includes_earlier(visibility: RoomHistoryVisibility) -> bool {
    matches!(
        visibility,
        RoomHistoryVisibility::Shared | RoomHistoryVisibility::WorldReadable
    )
}

/// The catalogue id of the note next to an invite candidate, if it has one.
fn invite_candidate_note(status: InviteTargetCandidateStatus) -> Option<&'static str> {
    match status {
        InviteTargetCandidateStatus::AlreadyInRoom => Some("dialog.inviteAlreadyInRoom"),
        InviteTargetCandidateStatus::InvitedToRoom => Some("dialog.inviteInvitedToRoom"),
        InviteTargetCandidateStatus::AlreadyInSpace => Some("dialog.inviteAlreadyInSpace"),
        InviteTargetCandidateStatus::InvitedToSpace => Some("dialog.inviteInvitedToSpace"),
        InviteTargetCandidateStatus::InvalidMatrixId => Some("dialog.inviteInvalidMatrixId"),
        InviteTargetCandidateStatus::Selectable | InviteTargetCandidateStatus::AlreadySelected => {
            None
        }
    }
}

const DEBOUNCE: std::time::Duration = std::time::Duration::from_millis(250);

impl InviteDialog {
    fn new(
        store: Entity<Store>,
        room_id: String,
        resume: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let existing_query = if resume {
            let workflow = &store.read(cx).state().invite_workflow;
            (workflow.query.room_id.as_deref() == Some(room_id.as_str())
                && !workflow.query.query.is_empty())
            .then(|| workflow.query.query.clone())
        } else {
            None
        };
        let open = room_id.clone();
        dispatch(&store, cx, "open the invitation", |request_id| {
            CoreCommand::App(AppCommand::OpenInviteWorkflow {
                request_id,
                room_id: open,
            })
        });
        let search = crate::ui::text_input("dialog.inviteSearch", window, cx);
        if let Some(query) = existing_query {
            search.update(cx, |input, cx| input.set_value(query, window, cx));
        }
        let observe = cx.observe(&store, |_, _, cx| cx.notify());
        let typing = cx.subscribe(&search, |this, _, event, cx| {
            if matches!(event, InputEvent::Change) {
                this.debounce = Some(cx.spawn(async move |this, cx| {
                    cx.background_executor().timer(DEBOUNCE).await;
                    let _ = this.update(cx, |this, cx| this.run_search(cx));
                }));
            }
        });
        let release = cx.on_release(|this, cx| {
            if !this.keep_workflow_open {
                dispatch(&this.store, cx, "close the invitation", |request_id| {
                    CoreCommand::App(AppCommand::CloseInviteWorkflow { request_id })
                });
            }
        });
        Self {
            store,
            room_id,
            search,
            focus_pending: true,
            keep_workflow_open: false,
            debounce: None,
            _subscriptions: vec![observe, typing, release],
        }
    }

    fn run_search(&mut self, cx: &mut Context<Self>) {
        let query = self.search.read(cx).value().trim().to_owned();
        let room_id = self.room_id.clone();
        dispatch(&self.store, cx, "search for people", |request_id| {
            CoreCommand::App(AppCommand::SearchInviteTargets {
                request_id,
                room_id,
                query,
            })
        });
    }

    fn select(&self, user_id: String, cx: &mut Context<Self>) {
        let room_id = self.room_id.clone();
        dispatch(&self.store, cx, "select the person", |request_id| {
            CoreCommand::App(AppCommand::SelectInviteTarget {
                request_id,
                room_id,
                user_id,
            })
        });
    }

    fn remove(&self, user_id: String, cx: &mut Context<Self>) {
        dispatch(&self.store, cx, "remove the person", |request_id| {
            CoreCommand::App(AppCommand::RemoveInviteTarget {
                request_id,
                user_id,
            })
        });
    }

    fn set_scope(&self, scope: InviteScopeSelection, cx: &mut Context<Self>) {
        let room_id = self.room_id.clone();
        dispatch(&self.store, cx, "choose where to invite", |request_id| {
            CoreCommand::App(AppCommand::SetInviteScope {
                request_id,
                room_id,
                scope,
            })
        });
    }

    fn send(&self, cx: &mut Context<Self>) {
        let state = self.store.read(cx).state().clone();
        let user_ids: Vec<String> = state
            .invite_workflow
            .selected_targets
            .iter()
            .map(|target| target.user_id.clone())
            .collect();
        if user_ids.is_empty() {
            return;
        }
        let scope = selected_scope(&state.invite_workflow);
        let room_id = self.room_id.clone();
        dispatch(&self.store, cx, "send the invitations", |request_id| {
            CoreCommand::Room(RoomCommand::InviteTargets {
                request_id,
                room_id,
                user_ids,
                scope,
            })
        });
    }
}

impl Render for InviteDialog {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if std::mem::take(&mut self.focus_pending) {
            self.search.update(cx, |input, cx| input.focus(window, cx));
        }
        let state = self.store.read(cx).state().clone();
        let workflow = &state.invite_workflow;
        let destination_kind = workflow
            .scope_plan
            .as_ref()
            .map(|plan| plan.destination_kind)
            .unwrap_or(InviteDestinationKind::Room);
        let mine = workflow.query.room_id.as_deref() == Some(self.room_id.as_str());
        let mut candidates: Vec<InviteTargetCandidate> = Vec::new();
        if mine {
            candidates.extend(workflow.query.explicit_user_id.clone());
            candidates.extend(workflow.query.candidates.iter().cloned());
        }
        let (pending, failed, done) = match &workflow.operation {
            InviteOperationState::Pending { room_id, .. } => {
                (*room_id == self.room_id, false, false)
            }
            InviteOperationState::Failed { room_id, .. } => {
                (false, *room_id == self.room_id, false)
            }
            InviteOperationState::Completed { room_id, .. } => {
                (false, false, *room_id == self.room_id)
            }
            _ => (false, false, false),
        };
        let selected = workflow.selected_targets.clone();
        let muted = cx.theme().muted_foreground;
        let store = self.store.clone();
        let search_value = self.search.read(cx).value();
        let has_query = !search_value.trim().is_empty();

        v_flex()
            .w_full()
            .min_w_0()
            .gap_3()
            .child(
                div()
                    .id("invite-search")
                    .w_full()
                    .test_text(search_value)
                    .child(Input::new(&self.search)),
            )
            .when(!selected.is_empty(), |this| {
                this.child(
                    v_flex()
                        .gap_1()
                        .child(
                            div()
                                .text_xs()
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(muted)
                                .child(t("dialog.inviteSelectedTargets")),
                        )
                        .child(h_flex().flex_wrap().gap_1().children(selected.iter().map(
                            |target| {
                                let user_id = target.user_id.clone();
                                Button::new(SharedString::from(format!("sel-{user_id}")))
                                    .small()
                                    .label(format!("{} ×", target.display_label))
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.remove(user_id.clone(), cx)
                                    }))
                            },
                        ))),
                )
            })
            .child(
                v_flex()
                    .max_h(rems(14.))
                    .overflow_y_scrollbar()
                    .id("invite-candidates")
                    .children(candidates.iter().map(|c| {
                        let selectable = c.status.is_selectable_for(destination_kind);
                        let user_id = c.user_id.clone();
                        let picture = c.avatar.clone();
                        let note = invite_candidate_note(c.status).map(t);
                        h_flex()
                            .gap_2()
                            .py_1()
                            .items_center()
                            .child(avatar::avatar(
                                &store,
                                picture.as_ref(),
                                &c.display_label,
                                &c.user_id,
                                28.,
                                cx,
                            ))
                            .child(
                                v_flex()
                                    .flex_1()
                                    .min_w_0()
                                    .child(
                                        div().truncate().text_sm().child(c.display_label.clone()),
                                    )
                                    .child(
                                        div()
                                            .truncate()
                                            .text_xs()
                                            .text_color(muted)
                                            .child(c.user_id.clone()),
                                    ),
                            )
                            .when_some(note, |this, note| {
                                this.child(div().text_xs().text_color(muted).child(note))
                            })
                            .child(
                                Button::new(SharedString::from(format!("pick-{user_id}")))
                                    .small()
                                    .label(t("action.add"))
                                    .disabled(!selectable)
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.select(user_id.clone(), cx)
                                    })),
                            )
                    })),
            )
            .when(candidates.is_empty() && has_query, |this| {
                this.child(note(t("dialog.inviteNoResults"), cx))
            })
            .when_some(workflow.history_policy, |this, policy| {
                let room_id = self.room_id.clone();
                let open_store = store.clone();
                this.child(
                    v_flex()
                        .gap_1()
                        .child(
                            div()
                                .text_xs()
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(muted)
                                .child(t("dialog.inviteHistory")),
                        )
                        .child(
                            div()
                                .text_sm()
                                .child(t(history_note(policy.current_visibility))),
                        )
                        .when(
                            policy.encrypted && includes_earlier(policy.current_visibility),
                            |this| {
                                this.child(
                                    div()
                                        .text_xs()
                                        .text_color(muted)
                                        .child(t("dialog.inviteHistoryEncryptedShared")),
                                )
                            },
                        )
                        .when(policy.can_edit, |this| {
                            this.child(
                                Button::new("invite-history-change")
                                    .link()
                                    .small()
                                    .label(t("dialog.inviteHistoryChange"))
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        this.keep_workflow_open = true;
                                        crate::ui::close_dialog(window, cx);
                                        super::open(
                                            Panel::RoomInfo {
                                                room_id: room_id.clone(),
                                            },
                                            cx,
                                        );
                                    })),
                            )
                        })
                        .when(
                            policy.readiness == InviteHistoryReadiness::RecoveryRequired,
                            |this| {
                                this.child(
                                    div()
                                        .text_xs()
                                        .text_color(muted)
                                        .child(t("dialog.inviteHistoryRecovery")),
                                )
                                .child(
                                    Button::new("invite-open-recovery")
                                        .link()
                                        .small()
                                        .label(t("settings.openRecovery"))
                                        .on_click(move |_, window, cx| {
                                            crate::ui::close_dialog(window, cx);
                                            crate::settings::SettingsDialog::open_page(
                                                open_store.clone(),
                                                crate::settings::Page::Encryption,
                                                window,
                                                cx,
                                            );
                                        }),
                                )
                            },
                        ),
                )
            })
            .when_some(workflow.scope_plan.clone(), |this, plan| {
                let chosen = selected_scope(workflow);
                let selected = plan.options.iter().position(|o| o.scope == chosen);
                let options = plan.options.clone();
                this.child(
                    v_flex()
                        .gap_1()
                        .child(
                            div()
                                .text_xs()
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(muted)
                                .child(t("dialog.inviteScope")),
                        )
                        .child(
                            RadioGroup::new("invite-scope")
                                .children(plan.options.iter().map(|o| o.label.clone()))
                                .when_some(selected, |group, at| group.selected_index(Some(at)))
                                .on_change(cx.listener(move |this, index: &usize, _, cx| {
                                    if let Some(option) = options.get(*index) {
                                        this.set_scope(option.scope.clone(), cx);
                                    }
                                })),
                        ),
                )
            })
            .when(failed, |this| {
                this.child(problem(t("room.operationFailed"), cx))
            })
            .when(done, |this| {
                this.child(div().text_sm().text_color(muted).child(t("action.done")))
            })
            .child(
                h_flex()
                    .justify_end()
                    .gap_2()
                    .child(
                        Button::new("invite-cancel")
                            .label(t("action.cancel"))
                            .on_click(|_, window, cx| crate::ui::close_dialog(window, cx)),
                    )
                    .child(
                        Button::new("invite-send")
                            .primary()
                            .label(t(if pending {
                                "action.sending"
                            } else {
                                "action.invite"
                            }))
                            .disabled(selected.is_empty() || pending)
                            .on_click(cx.listener(|this, _, _, cx| this.send(cx))),
                    ),
            )
    }
}

#[cfg(test)]
mod tests {
    use core::prelude::v1::test;

    use super::*;

    fn member(id: &str, label: &str, membership: RoomMemberMembership) -> RoomMemberSummary {
        RoomMemberSummary {
            membership,
            user_id: id.into(),
            display_name: None,
            display_label: label.into(),
            original_display_label: label.into(),
            avatar_url: None,
            power_level: Some(0),
            role: RoomMemberRole::User,
            role_options: Vec::new(),
            user_trust: None,
        }
    }

    #[core::prelude::v1::test]
    fn search_room_members_matches_either_width() {
        let full = [member(
            "@full:x",
            "ＡＢＣ ナカムラ",
            RoomMemberMembership::Joined,
        )];
        let half = [member(
            "@half:x",
            "ABC ナカムラ",
            RoomMemberMembership::Joined,
        )];
        assert_eq!(matching(&full, "abc"), vec![0]);
        assert_eq!(matching(&half, "ａｂｃ"), vec![0]);
        assert_eq!(matching(&full, "ﾅｶﾑﾗ"), vec![0]);
    }

    #[core::prelude::v1::test]
    fn search_matches_name_and_id_and_skips_join_requests() {
        let members = [
            member("@a:x", "Alice", RoomMemberMembership::Joined),
            member("@b:x", "Bob", RoomMemberMembership::Invited),
            member("@c:x", "Carol", RoomMemberMembership::Knocked),
        ];
        assert_eq!(matching(&members, ""), vec![0, 1]);
        assert_eq!(matching(&members, " ALI "), vec![0]);
        assert_eq!(matching(&members, "@b:"), vec![1]);
        assert!(matching(&members, "carol").is_empty());
    }

    #[core::prelude::v1::test]
    fn invite_candidate_note_matches_the_membership_and_exists_everywhere() {
        assert_eq!(
            invite_candidate_note(InviteTargetCandidateStatus::Selectable),
            None
        );
        assert_eq!(
            invite_candidate_note(InviteTargetCandidateStatus::AlreadySelected),
            None
        );
        assert_eq!(
            invite_candidate_note(InviteTargetCandidateStatus::AlreadyInRoom),
            Some("dialog.inviteAlreadyInRoom")
        );
        assert_eq!(
            invite_candidate_note(InviteTargetCandidateStatus::InvitedToRoom),
            Some("dialog.inviteInvitedToRoom")
        );
        assert_eq!(
            invite_candidate_note(InviteTargetCandidateStatus::AlreadyInSpace),
            Some("dialog.inviteAlreadyInSpace")
        );
        assert_eq!(
            invite_candidate_note(InviteTargetCandidateStatus::InvitedToSpace),
            Some("dialog.inviteInvitedToSpace")
        );
        assert_eq!(
            invite_candidate_note(InviteTargetCandidateStatus::InvalidMatrixId),
            Some("dialog.inviteInvalidMatrixId")
        );
        for id in [
            "dialog.inviteAlreadyInRoom",
            "dialog.inviteInvitedToRoom",
            "dialog.inviteAlreadyInSpace",
            "dialog.inviteInvitedToSpace",
        ] {
            crate::i18n::assert_in_every_catalogue(id);
        }
    }

    #[gpui_kit::test]
    fn rendered_invite_candidates_enable_parent_space_members_for_a_room(
        cx: &mut gpui_kit::TestAppContext,
    ) {
        use crate::store::Store;
        use gpui_kit::component::Root;
        use gpui_kit::test::TestWindowExt as _;
        use gpui_kit::AppContext as _;
        use koushi_gpui_bridge::{Bridge, BridgeMsg, state::AppState};

        cx.update(gpui_kit::init);
        cx.executor().allow_parking();
        let dir =
            std::env::temp_dir().join(format!("koushi-people-invite-{}", std::process::id()));
        let (bridge, _) = Bridge::start(dir).unwrap();
        let mut state = AppState::default();
        state.invite_workflow = serde_json::from_value(serde_json::json!({
            "query": {
                "room_id": "!room:example.invalid",
                "query": "person",
                "candidates": [
                    {
                        "user_id": "@space-joined:example.invalid",
                        "display_label": "Space Joined",
                        "source": "profile",
                        "status": "alreadyInSpace",
                    },
                    {
                        "user_id": "@space-invited:example.invalid",
                        "display_label": "Space Invited",
                        "source": "profile",
                        "status": "invitedToSpace",
                    },
                    {
                        "user_id": "@room-joined:example.invalid",
                        "display_label": "Room Joined",
                        "source": "profile",
                        "status": "alreadyInRoom",
                    },
                    {
                        "user_id": "@room-invited:example.invalid",
                        "display_label": "Room Invited",
                        "source": "profile",
                        "status": "invitedToRoom",
                    },
                ],
                "explicit_user_id": null,
            },
            "selected_targets": [],
            "scope_plan": {
                "room_id": "!room:example.invalid",
                "destination_kind": "room",
                "default_scope": {"kind": "roomOnly"},
                "options": [],
            },
            "selected_scope": {"kind": "roomOnly"},
            "history_policy": null,
            "operation": {"kind": "idle"},
        }))
        .unwrap();
        let store = cx.new(|cx| {
            Store::new(
                bridge,
                futures::stream::iter([BridgeMsg::State(Arc::new(state))]),
                cx,
            )
        });
        let (_, vcx) = cx.add_window_view(|window, cx| {
            let dialog = cx.new(|cx| {
                InviteDialog::new(
                    store.clone(),
                    "!room:example.invalid".into(),
                    false,
                    window,
                    cx,
                )
            });
            Root::new(dialog, window, cx)
        });
        vcx.run_until_parked();
        vcx.update(|window, cx| window.render_frame(cx));

        for (user_id, disabled) in [
            ("@space-joined:example.invalid", false),
            ("@space-invited:example.invalid", false),
            ("@room-joined:example.invalid", true),
            ("@room-invited:example.invalid", true),
        ] {
            let snapshot =
                vcx.update(|window, _| window.find(format!("pick-{user_id}")));
            assert_eq!(
                snapshot.disabled(),
                disabled.then_some(true),
                "pick button for {user_id}"
            );
        }
    }

    #[core::prelude::v1::test]
    fn user_ids_need_a_localpart_and_server() {
        assert!(valid_user_id("@a:b"));
        assert!(!valid_user_id("a:b"));
        assert!(!valid_user_id("@a:"));
        assert!(!valid_user_id("@a b:c"));
    }

    struct Pane(Entity<PeoplePanel>);

    impl Render for Pane {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div().w(px(400.)).h(px(600.)).child(self.0.clone())
        }
    }

    #[gpui_kit::test]
    fn the_member_list_has_a_scrollbar_that_drags(cx: &mut gpui_kit::TestAppContext) {
        use crate::store::Store;
        use gpui_kit::component::{
            Root, Theme,
            scroll::{ScrollbarHandle as _, ScrollbarMode},
        };
        use gpui_kit::{AppContext as _, MouseButton, point, px};
        use koushi_gpui_bridge::{Bridge, BridgeMsg, state::AppState};

        cx.update(gpui_kit::init);
        cx.executor().allow_parking();
        let dir = std::env::temp_dir().join(format!("koushi-people-scroll-{}", std::process::id()));
        let (bridge, _) = Bridge::start(dir).unwrap();
        let members: Vec<_> = (0..40)
            .map(|index| {
                serde_json::json!({
                    "membership": "joined",
                    "user_id": format!("@member{index}:example.invalid"),
                    "display_name": null,
                    "display_label": format!("Member {index}"),
                    "original_display_label": format!("Member {index}"),
                    "avatar_url": null,
                    "power_level": 0,
                    "role": "user",
                    "role_options": [],
                })
            })
            .collect();
        let mut state = AppState::default();
        state.room_management.selected_room_id = Some("!room:example.invalid".into());
        state.room_management.settings = Some(
            serde_json::from_value(serde_json::json!({
                "room_id": "!room:example.invalid",
                "name": "Room",
                "topic": null,
                "avatar_url": null,
                "join_rule": "invite",
                "history_visibility": "shared",
                "permissions": {
                    "can_edit_settings": true,
                    "can_change_join_rule": true,
                    "can_change_topic": true,
                    "can_edit_roles": false,
                    "can_invite": true,
                    "can_kick": false,
                    "can_ban": false,
                    "can_unban": false,
                },
                "members": members,
            }))
            .unwrap(),
        );
        let store = cx.new(|cx| {
            Store::new(
                bridge,
                futures::stream::iter([BridgeMsg::State(Arc::new(state))]),
                cx,
            )
        });
        let mut view: Option<Entity<PeoplePanel>> = None;
        let (_, vcx) = cx.add_window_view(|window, cx| {
            Theme::set_scrollbar_mode(ScrollbarMode::Always, cx);
            let panel = cx.new(|cx| {
                PeoplePanel::new(store.clone(), "!room:example.invalid".into(), window, cx)
            });
            view = Some(panel.clone());
            let pane = cx.new(|_| Pane(panel));
            Root::new(pane, window, cx)
        });
        let view = view.unwrap();
        let redraw = |vcx: &mut gpui_kit::VisualTestContext| {
            vcx.update(|window, cx| {
                window.draw(cx).clear(cx);
                window.draw(cx).clear(cx);
            });
        };
        vcx.run_until_parked();
        redraw(vcx);
        let overlay = vcx
            .debug_bounds("scrollbar-overlay")
            .expect("member list scrollbar overlay");
        let start = point(overlay.right() - px(5.), overlay.top() + px(10.));
        let end = point(start.x, overlay.center().y);
        let before = vcx.read(|cx| view.read(cx).scroll.offset().y);
        let left = MouseButton::Left;
        vcx.simulate_mouse_move(start, None, Modifiers::default());
        redraw(vcx);
        vcx.simulate_mouse_down(start, left, Modifiers::default());
        vcx.simulate_mouse_move(end, left, Modifiers::default());
        vcx.simulate_mouse_up(end, left, Modifiers::default());
        redraw(vcx);
        assert!(vcx.read(|cx| view.read(cx).scroll.offset().y) < before);
    }

    #[gpui_kit::test]
    fn many_join_requests_scroll_with_a_scrollbar(cx: &mut gpui_kit::TestAppContext) {
        use crate::store::Store;
        use gpui_kit::component::{Root, Theme, scroll::ScrollbarMode};
        use gpui_kit::test::TestWindowExt as _;
        use gpui_kit::{AppContext as _, MouseButton, point, px};
        use koushi_gpui_bridge::{Bridge, BridgeMsg, state::AppState};

        cx.update(gpui_kit::init);
        cx.executor().allow_parking();
        let dir = std::env::temp_dir().join(format!("koushi-people-knocks-{}", std::process::id()));
        let (bridge, _) = Bridge::start(dir).unwrap();
        let members: Vec<_> = (0..20)
            .map(|index| {
                serde_json::json!({
                    "membership": "knocked",
                    "user_id": format!("@knock{index}:example.invalid"),
                    "display_name": null,
                    "display_label": format!("Knock {index}"),
                    "original_display_label": format!("Knock {index}"),
                    "avatar_url": null,
                    "power_level": 0,
                    "role": "user",
                    "role_options": [],
                })
            })
            .collect();
        let mut state = AppState::default();
        state.room_management.selected_room_id = Some("!room:example.invalid".into());
        state.room_management.settings = Some(
            serde_json::from_value(serde_json::json!({
                "room_id": "!room:example.invalid",
                "name": "Room",
                "topic": null,
                "avatar_url": null,
                "join_rule": "invite",
                "history_visibility": "shared",
                "permissions": {
                    "can_edit_settings": true,
                    "can_change_join_rule": true,
                    "can_change_topic": true,
                    "can_edit_roles": false,
                    "can_invite": true,
                    "can_kick": true,
                    "can_ban": false,
                    "can_unban": false,
                },
                "members": members,
            }))
            .unwrap(),
        );
        let store = cx.new(|cx| {
            Store::new(
                bridge,
                futures::stream::iter([BridgeMsg::State(Arc::new(state))]),
                cx,
            )
        });
        let (_, vcx) = cx.add_window_view(|window, cx| {
            Theme::set_scrollbar_mode(ScrollbarMode::Always, cx);
            let panel = cx.new(|cx| {
                PeoplePanel::new(store.clone(), "!room:example.invalid".into(), window, cx)
            });
            let pane = cx.new(|_| Pane(panel));
            Root::new(pane, window, cx)
        });
        let redraw = |vcx: &mut gpui_kit::VisualTestContext| {
            vcx.update(|window, cx| {
                window.draw(cx).clear(cx);
                window.draw(cx).clear(cx);
            });
        };
        vcx.run_until_parked();
        redraw(vcx);
        let overlay = vcx
            .debug_bounds("scrollbar-overlay")
            .expect("join requests scrollbar overlay");
        let first = "accept-@knock0:example.invalid";
        let before = vcx.update(|window, _| window.find(first).bounds());
        let start = point(overlay.right() - px(5.), overlay.top() + px(10.));
        let end = point(start.x, overlay.center().y);
        let left = MouseButton::Left;
        vcx.simulate_mouse_move(start, None, Modifiers::default());
        redraw(vcx);
        vcx.simulate_mouse_down(start, left, Modifiers::default());
        vcx.simulate_mouse_move(end, left, Modifiers::default());
        vcx.simulate_mouse_up(end, left, Modifiers::default());
        redraw(vcx);
        let after = vcx.update(|window, _| window.try_find(first).map(|button| button.bounds()));
        assert!(
            after.is_none_or(|after| after.top() < before.top()),
            "dragging the scrollbar did not move the join requests"
        );
    }
}
