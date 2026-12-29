//! Members of a space, as the shipped client's Space people panel: who has
//! joined, who is invited, who is only in a room of the space, with search,
//! invitations (also of brand-new people), cancelling an invitation and
//! changing a role. Core says who may do what; nothing is derived here.

use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    base::TestTextExt as _,
    component::{
        ActiveTheme as _, Disableable as _, IconName, Sizable as _, WindowExt as _,
        button::{Button, ButtonVariant, ButtonVariants as _},
        h_flex,
        input::{Input, InputEvent, InputState},
        menu::{DropdownMenu as _, PopupMenuItem},
        scroll::ScrollableElement as _,
        v_flex,
    },
    *,
};
use koushi_gpui_bridge::{
    protocol::{AppCommand, CoreCommand, CoreEvent, IntentOutcome, RequestId, RoomCommand},
    state::{
        AppState, InviteOperationState, InviteScopeSelection, InviteTargetCandidateStatus,
        OperationFailureKind, RoomMemberRole, SpaceMemberEntry, SpaceMemberRoleOption,
        SpaceMembersOperationState, SpaceMembersState, normalize_cjk_search_text,
    },
};

use crate::{
    avatar,
    i18n::{t, tf, tn},
    sidebar::dispatch,
    store::{Store, StoreEvent},
    ui,
};

const DEBOUNCE: std::time::Duration = std::time::Duration::from_millis(250);

/// The three lists of the panel.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Section {
    Joined,
    Invited,
    ChildOnly,
}

impl Section {
    fn title(self) -> SharedString {
        t(match self {
            Section::Joined => "spaceMembers.sectionJoined",
            Section::Invited => "spaceMembers.sectionInvited",
            Section::ChildOnly => "spaceMembers.sectionChildOnly",
        })
    }
}

fn role_text(role: RoomMemberRole) -> SharedString {
    t(match role {
        RoomMemberRole::Creator => "room.roleCreator",
        RoomMemberRole::Administrator => "room.roleAdministrator",
        RoomMemberRole::Moderator => "room.roleModerator",
        RoomMemberRole::User => "room.roleUser",
    })
}

/// Entries of `entries` that match the search: label, original label or id.
pub fn matching<'a>(entries: &'a [SpaceMemberEntry], query: &str) -> Vec<&'a SpaceMemberEntry> {
    let needle = normalize_cjk_search_text(query.trim());
    entries
        .iter()
        .filter(|e| {
            needle.is_empty()
                || normalize_cjk_search_text(&e.display_label).contains(&needle)
                || normalize_cjk_search_text(&e.original_display_label).contains(&needle)
                || e.display_name
                    .as_deref()
                    .is_some_and(|n| normalize_cjk_search_text(n).contains(&needle))
                || normalize_cjk_search_text(&e.user_id).contains(&needle)
        })
        .collect()
}

/// Whether an operation of the list is running, which blocks the others.
pub fn busy(state: &SpaceMembersState) -> bool {
    matches!(
        state.operation,
        SpaceMembersOperationState::Loading { .. }
            | SpaceMembersOperationState::Inviting { .. }
            | SpaceMembersOperationState::CancellingInvite { .. }
            | SpaceMembersOperationState::UpdatingRole { .. }
    )
}

/// The text of a failed operation, if one is to be shown.
pub fn failure_id(state: &SpaceMembersState) -> Option<&'static str> {
    match &state.operation {
        SpaceMembersOperationState::RoleUpdateFailed { .. } => {
            Some("spaceMembers.roleUpdateFailed")
        }
        SpaceMembersOperationState::Failed { user_id, .. } => {
            let cancel = user_id
                .as_ref()
                .is_some_and(|u| state.space_invited.iter().any(|e| &e.user_id == u));
            Some(if cancel {
                "spaceMembers.cancelInviteFailed"
            } else if user_id.is_some() {
                "spaceMembers.inviteFailed"
            } else {
                "spaceMembers.loadFailed"
            })
        }
        _ => None,
    }
}

pub struct SpaceMembers {
    store: Entity<Store>,
    space_id: String,
    search: Entity<InputState>,
    invite_search: Entity<InputState>,
    invite_mode: bool,
    /// A person picked in the invite search, invited once Core has selected them.
    picked: Option<String>,
    search_request: Option<RequestId>,
    invite_search_failed: bool,
    debounce: Option<Task<()>>,
    loaded: bool,
    focus_invite: bool,
    _subscriptions: Vec<Subscription>,
}

impl SpaceMembers {
    pub fn new(
        store: Entity<Store>,
        space_id: String,
        invite_first: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let settings = space_id.clone();
        dispatch(&store, cx, "load the space", |request_id| {
            CoreCommand::Room(RoomCommand::LoadRoomSettings {
                request_id,
                room_id: settings,
            })
        });
        let search = crate::ui::text_input("spaceMembers.search", window, cx);
        let invite_search = crate::ui::text_input("dialog.inviteSearch", window, cx);
        let observe = cx.observe(&store, |this, _, cx| this.absorb(cx));
        let store_events = cx.subscribe(&store, |this, _, event, cx| {
            this.on_store_event(event, cx);
        });
        let typing = cx.subscribe(&search, |_, _, event, cx| {
            if matches!(event, InputEvent::Change) {
                cx.notify();
            }
        });
        let inviting = cx.subscribe(&invite_search, |this, _, event, cx| {
            if matches!(event, InputEvent::Change) {
                this.invite_search_failed = false;
                this.search_request = None;
                cx.notify();
                this.debounce = Some(cx.spawn(async move |this, cx| {
                    cx.background_executor().timer(DEBOUNCE).await;
                    let _ = this.update(cx, |this, cx| this.run_search(cx));
                }));
            }
        });
        // Leaving the panel resets the invitation workflow the search used.
        let release = cx.on_release(|this, cx| this.leave_invite_mode(cx));
        let mut this = Self {
            store,
            space_id,
            search,
            invite_search,
            invite_mode: false,
            picked: None,
            search_request: None,
            invite_search_failed: false,
            debounce: None,
            loaded: false,
            focus_invite: false,
            _subscriptions: vec![observe, store_events, typing, inviting, release],
        };
        this.absorb(cx);
        if invite_first {
            this.enter_invite_mode(cx);
        }
        this
    }

    /// Asks Core for the members once it has this space selected, and sends
    /// the invitation of the person picked once Core has selected them.
    fn absorb(&mut self, cx: &mut Context<Self>) {
        let state = self.store.read(cx).state().clone();
        let members = &state.space_members;
        if !self.loaded && members.selected_space_id.as_deref() == Some(self.space_id.as_str()) {
            self.loaded = true;
            let (space_id, generation) = (self.space_id.clone(), members.generation);
            dispatch(&self.store, cx, "load the members", |request_id| {
                CoreCommand::Room(RoomCommand::LoadSpaceMembers {
                    request_id,
                    space_id,
                    generation,
                })
            });
        }
        if let Some(user) = self.picked.clone() {
            let selected = &state.invite_workflow.selected_targets;
            if selected.len() == 1 && selected[0].user_id == user {
                self.picked = None;
                let (room_id, user_ids) = (self.space_id.clone(), vec![user]);
                dispatch(&self.store, cx, "send the invitation", |request_id| {
                    CoreCommand::Room(RoomCommand::InviteTargets {
                        request_id,
                        room_id,
                        user_ids,
                        scope: InviteScopeSelection::RoomOnly,
                    })
                });
            }
        }
        cx.notify();
    }

    fn on_store_event(&mut self, event: &StoreEvent, cx: &mut Context<Self>) {
        match event {
            StoreEvent::Failed { request_id, .. } if self.search_request == Some(*request_id) => {
                self.search_request = None;
                self.invite_search_failed = true;
                cx.notify();
            }
            StoreEvent::Core(CoreEvent::IntentLifecycle {
                request_id,
                outcome,
                ..
            }) if self.search_request == Some(*request_id) => {
                self.search_request = None;
                self.invite_search_failed = !matches!(outcome, IntentOutcome::Committed);
                cx.notify();
            }
            _ => {}
        }
    }

    fn enter_invite_mode(&mut self, cx: &mut Context<Self>) {
        self.invite_mode = true;
        self.focus_invite = true;
        self.invite_search_failed = false;
        self.search_request = None;
        let room_id = self.space_id.clone();
        dispatch(&self.store, cx, "open the invitation", |request_id| {
            CoreCommand::App(AppCommand::OpenInviteWorkflow {
                request_id,
                room_id,
            })
        });
        cx.notify();
    }

    fn leave_invite_mode(&mut self, cx: &mut App) {
        self.invite_search_failed = false;
        self.search_request = None;
        if !std::mem::take(&mut self.invite_mode) {
            return;
        }
        dispatch(&self.store, cx, "close the invitation", |request_id| {
            CoreCommand::App(AppCommand::CloseInviteWorkflow { request_id })
        });
    }

    fn run_search(&mut self, cx: &mut Context<Self>) {
        let query = self.invite_search.read(cx).value().trim().to_owned();
        let room_id = self.space_id.clone();
        self.invite_search_failed = false;
        let has_query = !query.is_empty();
        let request_id = self.store.read(cx).bridge().send(|request_id| {
            CoreCommand::App(AppCommand::SearchInviteTargets {
                request_id,
                room_id,
                query,
            })
        });
        self.search_request = has_query.then_some(request_id);
        cx.notify();
    }

    /// Selects only this person in Core's workflow; the invitation follows.
    fn pick(&mut self, user_id: String, cx: &mut Context<Self>) {
        let state = self.store.read(cx).state().clone();
        for target in &state.invite_workflow.selected_targets {
            if target.user_id != user_id {
                let other = target.user_id.clone();
                dispatch(&self.store, cx, "remove the person", |request_id| {
                    CoreCommand::App(AppCommand::RemoveInviteTarget {
                        request_id,
                        user_id: other,
                    })
                });
            }
        }
        self.picked = Some(user_id.clone());
        let room_id = self.space_id.clone();
        dispatch(&self.store, cx, "select the person", |request_id| {
            CoreCommand::App(AppCommand::SelectInviteTarget {
                request_id,
                room_id,
                user_id,
            })
        });
        self.absorb(cx);
    }

    fn invite_up(&self, user_id: String, cx: &mut App) {
        let (space_id, generation) = (
            self.space_id.clone(),
            self.store.read(cx).state().space_members.generation,
        );
        dispatch(&self.store, cx, "invite the person", |request_id| {
            CoreCommand::Room(RoomCommand::InviteUserToSpace {
                request_id,
                space_id,
                user_id,
                generation,
            })
        });
    }

    fn cancel_invite(&self, user_id: String, cx: &mut App) {
        let (space_id, generation) = (
            self.space_id.clone(),
            self.store.read(cx).state().space_members.generation,
        );
        dispatch(&self.store, cx, "cancel the invitation", |request_id| {
            CoreCommand::Room(RoomCommand::CancelSpaceInvite {
                request_id,
                space_id,
                user_id,
                generation,
            })
        });
    }

    /// Changes a role; one that Core marks as needing it is confirmed first.
    fn set_role(
        &self,
        entry: &SpaceMemberEntry,
        option: SpaceMemberRoleOption,
        window: &mut Window,
        cx: &mut App,
    ) {
        let Some(current) = entry.power_level else {
            return;
        };
        let store = self.store.clone();
        let space_id = self.space_id.clone();
        let user_id = entry.user_id.clone();
        let send = move |confirmed: bool, cx: &mut App| {
            let state = store.read(cx).state().clone();
            let (space_id, user_id) = (space_id.clone(), user_id.clone());
            let (generation, revision) = (
                state.space_members.generation,
                state.space_members.power_levels_revision.clone(),
            );
            dispatch(&store, cx, "change the role", |request_id| {
                CoreCommand::Room(RoomCommand::UpdateSpaceMemberRole {
                    request_id,
                    space_id,
                    user_id,
                    generation,
                    expected_power_levels_revision: revision,
                    expected_power_level: current,
                    power_level: option.power_level,
                    confirmed,
                })
            });
        };
        if !option.requires_confirmation {
            send(false, cx);
            return;
        }
        let (name, role) = (entry.display_label.clone(), role_text(option.role));
        window.open_alert_dialog(cx, move |dialog, _, _| {
            let send = send.clone();
            dialog
                .title(t("spaceMembers.roleConfirmTitle"))
                .description(tf(
                    "spaceMembers.roleConfirmCopy",
                    &[("name", &name), ("role", &role)],
                ))
                .ok_text(t("spaceMembers.roleConfirmAction"))
                .ok_variant(ButtonVariant::Danger)
                .show_cancel(true)
                .cancel_text(t("action.cancel"))
                .on_ok(move |_, _, cx| {
                    send(true, cx);
                    true
                })
        });
    }

    fn row(
        &self,
        section: Section,
        entry: &SpaceMemberEntry,
        state: &AppState,
        can_invite: bool,
        can_cancel: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let members = &state.space_members;
        let blocked = busy(members);
        let muted = cx.theme().muted_foreground;
        let picture = avatar::user_avatar(state, &entry.user_id);
        let pending_cancel = matches!(
            &members.operation,
            SpaceMembersOperationState::CancellingInvite { user_id, .. } if *user_id == entry.user_id
        );
        let editable =
            section == Section::Joined && members.can_edit_roles && !entry.role_options.is_empty();
        // The role control already states the role; a chip would repeat it.
        let chip = (!editable
            && matches!(
                entry.role,
                RoomMemberRole::Creator | RoomMemberRole::Administrator
            ))
        .then(|| role_text(entry.role));
        let context =
            (section == Section::ChildOnly && !entry.child_room_ids.is_empty()).then(|| {
                let labels: Vec<String> = entry
                    .child_room_ids
                    .iter()
                    .filter_map(|id| {
                        state
                            .rooms
                            .iter()
                            .find(|r| &r.room_id == id)
                            .map(|r| r.display_label.clone())
                    })
                    .filter(|l| !l.trim().is_empty())
                    .collect();
                if entry.child_room_ids.len() <= 2 && labels.len() == entry.child_room_ids.len() {
                    tf(
                        "spaceMembers.childRoomContext",
                        &[("rooms", &labels.join(", "))],
                    )
                } else {
                    tn(
                        "spaceMembers.childRoomCount",
                        entry.child_room_ids.len() as u64,
                    )
                }
            });
        let id = SharedString::from(format!("space-member-{}", entry.user_id));
        let user_id = entry.user_id.clone();
        let this = cx.entity().downgrade();
        let entry_for_menu = entry.clone();
        ui::list_row(id.clone(), false, cx)
            .test_support()
            .child(avatar::avatar(
                &self.store,
                picture.as_ref(),
                &entry.display_label,
                &entry.user_id,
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
                            .items_center()
                            .child(
                                div()
                                    .min_w_0()
                                    .truncate()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child(entry.display_label.clone()),
                            )
                            .when_some(chip, |this, chip| {
                                this.child(
                                    div().flex_none().text_xs().text_color(muted).child(chip),
                                )
                            }),
                    )
                    .when_some(context, |this, context| {
                        this.child(div().truncate().text_xs().text_color(muted).child(context))
                    }),
            )
            .when(editable, |row| {
                let menu_entry = entry_for_menu.clone();
                row.child(
                    Button::new(SharedString::from(format!("role-{}", entry.user_id)))
                        .xsmall()
                        .outline()
                        .label(role_text(entry.role))
                        .tooltip(tf(
                            "spaceMembers.roleSelect",
                            &[("name", &entry.display_label)],
                        ))
                        .disabled(blocked)
                        .dropdown_menu(move |menu, _, _| {
                            menu_entry.role_options.iter().fold(menu, |menu, option| {
                                let (this, entry, option) =
                                    (this.clone(), menu_entry.clone(), *option);
                                menu.item(
                                    PopupMenuItem::new(role_text(option.role))
                                        .checked(Some(option.power_level) == entry.power_level)
                                        .on_click(move |_, window, cx| {
                                            let (entry, option) = (entry.clone(), option);
                                            let _ = this.update(cx, |this, cx| {
                                                this.set_role(&entry, option, window, cx)
                                            });
                                        }),
                                )
                            })
                        }),
                )
            })
            .when(section == Section::ChildOnly, |row| {
                let uid = user_id.clone();
                row.child(
                    Button::new(SharedString::from(format!("invite-{}", entry.user_id)))
                        .xsmall()
                        .outline()
                        .label(t(if entry.invite_pending {
                            "spaceMembers.invitePending"
                        } else {
                            "spaceMembers.invite"
                        }))
                        .disabled(!can_invite || entry.invite_pending || blocked)
                        .on_click(
                            cx.listener(move |this, _, _, cx| this.invite_up(uid.clone(), cx)),
                        ),
                )
            })
            .when(section == Section::Invited, |row| {
                let uid = user_id.clone();
                row.child(
                    Button::new(SharedString::from(format!("cancel-{}", entry.user_id)))
                        .xsmall()
                        .outline()
                        .label(t(if pending_cancel {
                            "spaceMembers.cancelInvitePending"
                        } else {
                            "spaceMembers.cancelInvite"
                        }))
                        .disabled(!can_cancel || blocked)
                        .on_click(
                            cx.listener(move |this, _, _, cx| this.cancel_invite(uid.clone(), cx)),
                        ),
                )
            })
            .into_any_element()
    }

    fn invite_view(&mut self, state: &AppState, can_invite: bool, cx: &mut Context<Self>) -> Div {
        let workflow = &state.invite_workflow;
        let mine = workflow.query.room_id.as_deref() == Some(self.space_id.as_str());
        let mut candidates = Vec::new();
        if mine {
            candidates.extend(workflow.query.explicit_user_id.clone());
            candidates.extend(workflow.query.candidates.iter().cloned());
        }
        let (pending, failed) = match &workflow.operation {
            InviteOperationState::Pending { room_id, .. } => (*room_id == self.space_id, false),
            InviteOperationState::Failed { room_id, .. } => (false, *room_id == self.space_id),
            _ => (false, false),
        };
        let has_query = !self.invite_search.read(cx).value().trim().is_empty();
        let muted = cx.theme().muted_foreground;
        let joined: Vec<&str> = state
            .space_members
            .space_joined
            .iter()
            .map(|e| e.user_id.as_str())
            .collect();
        let invited: Vec<&str> = state
            .space_members
            .space_invited
            .iter()
            .map(|e| e.user_id.as_str())
            .collect();
        let no_candidates = candidates.is_empty();
        v_flex()
            .gap_2()
            .child(ui::muted(t("dialog.inviteSearchHelp"), cx))
            .when(self.invite_search_failed, |this| {
                let text = t("dialog.inviteSearchFailed");
                this.child(ui::problem(text.clone(), cx).test_text(text))
            })
            .when(failed, |this| {
                this.child(ui::problem(t("spaceMembers.inviteFailed"), cx))
            })
            .children(candidates.into_iter().map(|c| {
                let status = if pending {
                    Some("spaceMembers.inviting")
                } else if joined.contains(&c.user_id.as_str()) {
                    Some("spaceMembers.joined")
                } else if invited.contains(&c.user_id.as_str()) {
                    Some("spaceMembers.invited")
                } else {
                    None
                };
                let selectable = status.is_none()
                    && can_invite
                    && matches!(
                        c.status,
                        InviteTargetCandidateStatus::Selectable
                            | InviteTargetCandidateStatus::AlreadySelected
                    );
                let uid = c.user_id.clone();
                h_flex()
                    .gap_2()
                    .items_center()
                    .child(avatar::avatar(
                        &self.store,
                        c.avatar.as_ref(),
                        &c.display_label,
                        &c.user_id,
                        28.,
                        cx,
                    ))
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .child(div().truncate().text_sm().child(c.display_label.clone()))
                            .child(
                                div()
                                    .truncate()
                                    .text_xs()
                                    .text_color(muted)
                                    .child(c.user_id.clone()),
                            ),
                    )
                    .child(
                        Button::new(SharedString::from(format!("pick-{}", c.user_id)))
                            .small()
                            .label(status.map(t).unwrap_or_else(|| t("space.invite")))
                            .tooltip(tf("dialog.invitePerson", &[("name", &c.display_label)]))
                            .disabled(!selectable)
                            .on_click(
                                cx.listener(move |this, _, _, cx| this.pick(uid.clone(), cx)),
                            ),
                    )
            }))
            .when(
                !self.invite_search_failed
                    && (!mine || self.search_request.is_some())
                    && has_query
                    && no_candidates,
                |this| this.child(ui::note(t("dialog.inviteSearching"), cx)),
            )
            .when(
                !self.invite_search_failed
                    && mine
                    && self.search_request.is_none()
                    && has_query
                    && no_candidates,
                |this| this.child(ui::note(t("dialog.inviteNoResults"), cx)),
            )
    }
}

impl Render for SpaceMembers {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let state = self.store.read(cx).state().clone();
        let members = &state.space_members;
        let settings = state
            .room_management
            .settings
            .as_ref()
            .filter(|s| s.room_id == self.space_id);
        // Without this space's settings Core has not said who may do what.
        let can_invite = settings.is_some_and(|s| s.permissions.can_invite) && !busy(members);
        let can_cancel = settings.is_some_and(|s| s.permissions.can_kick);
        let query = self.search.read(cx).value().to_string();
        let sections = [
            (Section::Joined, matching(&members.space_joined, &query)),
            (Section::Invited, matching(&members.space_invited, &query)),
            (
                Section::ChildOnly,
                matching(&members.child_room_only, &query),
            ),
        ];
        let any = sections.iter().any(|(_, entries)| !entries.is_empty());
        let failure = failure_id(members);
        let reload = matches!(
            members.operation,
            SpaceMembersOperationState::RoleUpdateFailed { .. }
        );
        let _ = OperationFailureKind::Invalid;
        let invite_mode = self.invite_mode;
        let invite_body = invite_mode.then(|| self.invite_view(&state, can_invite, cx));
        let rows: Vec<AnyElement> = if invite_mode {
            Vec::new()
        } else {
            sections
                .iter()
                .filter(|(_, entries)| !entries.is_empty())
                .flat_map(|(section, entries)| {
                    let title = div()
                        .px_2()
                        .pt_2()
                        .text_xs()
                        .font_weight(FontWeight::BOLD)
                        .text_color(cx.theme().muted_foreground)
                        .child(section.title())
                        .into_any_element();
                    let list: Vec<AnyElement> = entries
                        .iter()
                        .map(|e| self.row(*section, e, &state, can_invite, can_cancel, cx))
                        .collect();
                    std::iter::once(title).chain(list)
                })
                .collect()
        };
        if std::mem::take(&mut self.focus_invite) {
            self.invite_search
                .update(cx, |input, cx| input.focus(window, cx));
        }
        v_flex()
            .id("space-members")
            .size_full()
            .min_w_0()
            .min_h_0()
            .gap_2()
            .p_3()
            .child(
                h_flex()
                    .gap_2()
                    .items_center()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(t(if invite_mode {
                                "room.invitePeople"
                            } else {
                                "spaceMembers.title"
                            })),
                    )
                    .when(!invite_mode, |this| {
                        this.child(ui::muted(
                            tn(
                                "spaceMembers.joinedCount",
                                members.space_joined.len() as u64,
                            ),
                            cx,
                        ))
                        .when(
                            settings.is_none_or(|s| s.permissions.can_invite),
                            |this| {
                                this.child(
                                    Button::new("space-members-invite")
                                        .ghost()
                                        .small()
                                        .icon(IconName::Plus)
                                        .tooltip(t(if busy(members) {
                                            "spaceMembers.inviteOperationPending"
                                        } else if settings.is_none() {
                                            "spaceMembers.inviteSettingsUnavailable"
                                        } else {
                                            "room.invitePeople"
                                        }))
                                        .disabled(!can_invite)
                                        .on_click(
                                            cx.listener(|this, _, _, cx| {
                                                this.enter_invite_mode(cx)
                                            }),
                                        ),
                                )
                            },
                        )
                    }),
            )
            .child(if invite_mode {
                h_flex()
                    .gap_2()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(Input::new(&self.invite_search)),
                    )
                    .child(
                        Button::new("space-members-invite-back")
                            .label(t("action.cancel"))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.leave_invite_mode(cx);
                                this.invite_search.update(cx, |_, _| {});
                                cx.notify();
                            })),
                    )
            } else {
                h_flex().child(div().w_full().child(Input::new(&self.search)))
            })
            .when_some(failure, |this, id| this.child(ui::problem(t(id), cx)))
            .when(reload, |this| {
                this.child(
                    h_flex().child(
                        Button::new("space-members-reload")
                            .label(t("spaceMembers.roleReload"))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.loaded = false;
                                this.absorb(cx);
                            })),
                    ),
                )
            })
            .child(
                v_flex()
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scrollbar()
                    .id("space-members-list")
                    .when_some(invite_body, |this, body| this.child(body))
                    .children(rows)
                    .when(!invite_mode && !any, |this| {
                        this.child(ui::note(t("spaceMembers.noResults"), cx))
                    }),
            )
    }
}
