//! The information panel of a space, in the order of the shipped client's
//! `SpaceInfoPanel`: title and id, summary tiles, names, description, access,
//! rooms, preferences, history export and the entries to the other panels.
//!
//! Every count and permission is Core's: the rooms tile is the one number
//! Core does not give (see the report), members come from the settings Core
//! loaded for this space, and unread is the total Core puts on the rail.

use std::collections::BTreeSet;

use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    base::TestTextExt as _,
    component::{
        ActiveTheme as _, Disableable as _, Icon, Sizable as _,
        button::{Button, ButtonVariants as _},
        checkbox::Checkbox,
        h_flex,
        input::{Input, InputEvent, InputState, Textarea, TextareaState},
        v_flex,
    },
    *,
};
use koushi_gpui_bridge::{
    protocol::{AppCommand, CoreCommand, RequestId, RoomCommand},
    state::{
        AppState, LocalIndexingOverride, LocalIndexingSource, NavigationPreferenceUpdate,
        OperationFailureKind, RoomJoinRule, RoomManagementOperationKind,
        RoomManagementOperationState, RoomSettingChange, SpaceChildMembership,
        SpaceChildSuggestedEditState, SpaceChildSummary, SpaceLocalPresentation, SpaceSummary,
        compose_sidebar_for_state, effective_space_indexing_policy, indexing_override_for,
        room_activity_unread_count,
    },
};

use super::{Panel, ui::body_scrolled};
use crate::{
    i18n::{t, tf},
    panels,
    picture::PictureEditor,
    settings::{HistoryExportTarget, open_history_export},
    sidebar::dispatch,
    store::{Store, StoreEvent},
    ui,
};

/// Mirrors the Rust limits of a device-local name and icon.
const MAX_LOCAL_NAME: usize = 128;
const MAX_LOCAL_ICON: usize = 12;

/// Index of the access section among the children of the scrolling body, for
/// the entry that brings it into view.
const ACCESS_CHILD: usize = 4;

/// What the panel edits in place.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Property {
    Name,
    Icon,
    Description,
}

/// The two choices of the access section. Private is the `invite` rule.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Access {
    Public,
    Invite,
}

impl Access {
    fn rule(self) -> RoomJoinRule {
        match self {
            Access::Public => RoomJoinRule::Public,
            Access::Invite => RoomJoinRule::Invite,
        }
    }

    fn label(self) -> &'static str {
        match self {
            Access::Public => "space.accessMakePublic",
            Access::Invite => "space.accessMakePrivate",
        }
    }
}

/// A change this panel sent, so its result shows on the card that asked.
#[derive(Clone, Debug)]
struct Submission<T> {
    target: T,
    request: RequestId,
    /// Core refused the command.
    rejected: bool,
    /// A failure already in Core's state when this was sent is not its result.
    prior_failure: Option<u64>,
}

/// How a card reports its change.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Status {
    Saving,
    Saved,
    Failed,
}

/// The status of a local presentation change: saved once Core's value is the
/// submitted one, saving until then, failed when Core refused it.
pub fn local_status(rejected: bool, confirmed: &str, target: &str) -> Status {
    if rejected {
        Status::Failed
    } else if confirmed.trim() == target {
        Status::Saved
    } else {
        Status::Saving
    }
}

/// The text of a failed suggestion or change.
fn failure_text(kind: OperationFailureKind) -> SharedString {
    crate::explore::failure_text(kind)
}

/// Text for the join rule shown as the current access.
pub fn access_mode_id(rule: RoomJoinRule) -> &'static str {
    match rule {
        RoomJoinRule::Public => "space.accessPublic",
        RoomJoinRule::Invite => "space.accessInvite",
        RoomJoinRule::Knock => "space.accessKnock",
        RoomJoinRule::Restricted => "space.accessRestricted",
        RoomJoinRule::KnockRestricted => "space.accessKnockRestricted",
        RoomJoinRule::Private => "space.accessPrivate",
        RoomJoinRule::Unknown => "space.accessUnknown",
    }
}

fn rule_name_id(rule: RoomJoinRule) -> &'static str {
    match rule {
        RoomJoinRule::Public => "room.joinRulePublic",
        RoomJoinRule::Invite => "room.joinRuleInvite",
        RoomJoinRule::Knock => "room.joinRuleKnock",
        RoomJoinRule::Restricted => "room.joinRuleRestricted",
        RoomJoinRule::KnockRestricted => "room.joinRuleKnockRestricted",
        RoomJoinRule::Private => "room.joinRulePrivate",
        RoomJoinRule::Unknown => "room.joinRuleUnknown",
    }
}

fn membership_id(membership: SpaceChildMembership) -> &'static str {
    match membership {
        SpaceChildMembership::Invited => "roomList.membershipInvited",
        SpaceChildMembership::Knocked => "roomList.membershipKnocked",
        SpaceChildMembership::Unknown => "roomList.membershipUnknown",
        _ => "roomList.membershipNotJoined",
    }
}

/// A name for a child room: its own, else its id.
fn child_label(child: &SpaceChildSummary) -> String {
    if child.display_name.trim().is_empty() {
        child.room_id.clone()
    } else {
        child.display_name.clone()
    }
}

/// The space an id names, if it is one of the account's.
pub fn space_of<'a>(state: &'a AppState, id: &str) -> Option<&'a SpaceSummary> {
    state.spaces.iter().find(|space| space.space_id == id)
}

/// Rooms of the space the account has joined, as Core lists them.
pub fn joined_children<'a>(
    state: &'a AppState,
    space: &SpaceSummary,
) -> Vec<&'a koushi_gpui_bridge::state::RoomSummary> {
    space
        .child_room_ids
        .iter()
        .filter_map(|id| state.rooms.iter().find(|room| room.room_id == *id))
        .filter(|room| !room.is_dm)
        .collect()
}

/// Children the space advertises that the account is not in.
pub fn outside_children<'a>(
    state: &'a AppState,
    space: &SpaceSummary,
) -> Vec<&'a SpaceChildSummary> {
    let joined: BTreeSet<&str> = joined_children(state, space)
        .iter()
        .map(|room| room.room_id.as_str())
        .collect();
    children_of(state, &space.space_id)
        .iter()
        .filter(|child| {
            !joined.contains(child.room_id.as_str())
                && child.membership != SpaceChildMembership::Joined
        })
        .collect()
}

/// The children Core loaded for `space_id`; nothing while another space is
/// the selected one.
pub fn children_of<'a>(state: &'a AppState, space_id: &str) -> &'a [SpaceChildSummary] {
    if state.space_children.selected_space_id.as_deref() == Some(space_id) {
        &state.space_children.children
    } else {
        &[]
    }
}

/// How many rooms the space has: the joined ones plus every advertised child.
/// Core gives no such number, so this is the shipped client's own count.
pub fn room_count(state: &AppState, space: &SpaceSummary) -> usize {
    let mut ids: BTreeSet<&str> = joined_children(state, space)
        .iter()
        .map(|room| room.room_id.as_str())
        .collect();
    ids.extend(
        children_of(state, &space.space_id)
            .iter()
            .map(|child| child.room_id.as_str()),
    );
    ids.len()
}

/// The unread total Core shows on the space's rail tile.
pub fn unread_total(state: &AppState, space_id: &str) -> u64 {
    compose_sidebar_for_state(state)
        .space_rail
        .iter()
        .find(|item| item.space_id == space_id)
        .map(|item| item.unread_count)
        .unwrap_or(0)
}

/// The command that suggests (or stops suggesting) `child_room_id`.
pub fn suggested_command(
    request_id: RequestId,
    space_id: String,
    child_room_id: String,
    suggested: bool,
) -> CoreCommand {
    CoreCommand::Room(RoomCommand::SetSpaceChildSuggested {
        request_id,
        space_id,
        child_room_id,
        suggested,
    })
}

struct Editor {
    input: Entity<InputState>,
    editing: bool,
}

pub struct SpaceInfoPanel {
    store: Entity<Store>,
    space_id: String,
    name: Editor,
    icon: Editor,
    picture: Entity<PictureEditor>,
    description: Entity<TextareaState>,
    editing_description: bool,
    scroll: ScrollHandle,
    local: Option<(Property, Submission<String>)>,
    topic: Option<Submission<Option<String>>>,
    access: Option<Submission<Access>>,
    confirming: Option<Access>,
    suggest_failed: Option<(String, OperationFailureKind)>,
    _subscriptions: Vec<Subscription>,
}

impl SpaceInfoPanel {
    pub fn new(
        store: Entity<Store>,
        space_id: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let load = space_id.clone();
        dispatch(&store, cx, "load the space details", |request_id| {
            CoreCommand::Room(RoomCommand::LoadRoomSettings {
                request_id,
                room_id: load,
            })
        });
        let editor = |placeholder: SharedString, window: &mut Window, cx: &mut Context<Self>| {
            cx.new(|cx| InputState::new(window, cx).placeholder(placeholder))
        };
        let name = editor(t("space.localNamePlaceholder"), window, cx);
        let icon = editor(t("space.localIconPlaceholder"), window, cx);
        let description = cx.new(|cx| {
            TextareaState::new(window, cx)
                .auto_grow(2, 8)
                .placeholder(t("space.description"))
        });
        let picture = cx.new(|cx| PictureEditor::new(store.clone(), space_id.clone(), cx));
        let observe = cx.observe(&store, |_, _, cx| cx.notify());
        let failed = cx.subscribe(&store, |this, _, event: &StoreEvent, cx| {
            if let StoreEvent::Failed { request_id, .. } = event {
                this.refused(*request_id, cx);
            }
        });
        let on_name = cx.subscribe_in(&name, window, |this, input, event, window, cx| {
            if matches!(event, InputEvent::PressEnter { .. })
                && !input.update(cx, |input, _| input.is_composing())
            {
                this.save(Property::Name, window, cx);
            }
        });
        let on_icon = cx.subscribe_in(&icon, window, |this, input, event, window, cx| {
            if matches!(event, InputEvent::PressEnter { .. })
                && !input.update(cx, |input, _| input.is_composing())
            {
                this.save(Property::Icon, window, cx);
            }
        });
        Self {
            store,
            space_id,
            name: Editor {
                input: name,
                editing: false,
            },
            icon: Editor {
                input: icon,
                editing: false,
            },
            picture,
            description,
            editing_description: false,
            scroll: ScrollHandle::new(),
            local: None,
            topic: None,
            access: None,
            confirming: None,
            suggest_failed: None,
            _subscriptions: vec![observe, failed, on_name, on_icon],
        }
    }

    fn send(
        &self,
        cx: &mut Context<Self>,
        build: impl FnOnce(RequestId) -> CoreCommand,
    ) -> RequestId {
        self.store.update(cx, |store, _| store.bridge().send(build))
    }

    /// Core refused one of this panel's commands.
    fn refused(&mut self, request: RequestId, cx: &mut Context<Self>) {
        if let Some((_, submission)) = &mut self.local
            && submission.request == request
        {
            submission.rejected = true;
        }
        if let Some(submission) = &mut self.topic
            && submission.request == request
        {
            submission.rejected = true;
        }
        if let Some(submission) = &mut self.access
            && submission.request == request
        {
            submission.rejected = true;
        }
        cx.notify();
    }

    fn state(&self, cx: &App) -> std::sync::Arc<AppState> {
        self.store.read(cx).state().clone()
    }

    /// The value Core holds for a local field.
    fn confirmed(state: &AppState, space_id: &str, property: Property) -> String {
        let presentation = state.navigation.space_local_presentations.0.get(space_id);
        match property {
            Property::Name => presentation.and_then(|p| p.name.clone()),
            Property::Icon => presentation.and_then(|p| p.icon.clone()),
            Property::Description => state
                .room_management
                .settings
                .as_ref()
                .filter(|s| s.room_id == space_id)
                .and_then(|s| s.topic.clone()),
        }
        .unwrap_or_default()
    }

    fn begin_edit(&mut self, property: Property, window: &mut Window, cx: &mut Context<Self>) {
        let state = self.state(cx);
        let text = Self::confirmed(&state, &self.space_id, property);
        match property {
            Property::Name | Property::Icon => {
                let editor = if property == Property::Name {
                    &mut self.name
                } else {
                    &mut self.icon
                };
                editor.editing = true;
                editor.input.update(cx, |input, cx| {
                    input.set_value(text, window, cx);
                    input.focus(window, cx);
                });
            }
            Property::Description => {
                self.editing_description = true;
                self.description
                    .update(cx, |input, cx| input.set_value(text, window, cx));
            }
        }
        cx.notify();
    }

    fn cancel_edit(&mut self, property: Property, cx: &mut Context<Self>) {
        match property {
            Property::Name => self.name.editing = false,
            Property::Icon => self.icon.editing = false,
            Property::Description => self.editing_description = false,
        }
        cx.notify();
    }

    /// Saves what the field holds.
    fn save(&mut self, property: Property, _: &mut Window, cx: &mut Context<Self>) {
        let value = match property {
            Property::Name => self.name.input.read(cx).value().to_string(),
            Property::Icon => self.icon.input.read(cx).value().to_string(),
            Property::Description => self.description.read(cx).value().to_string(),
        };
        self.submit(property, value.trim().to_owned(), cx);
    }

    /// Sends `next` for the property; an empty text clears it.
    fn submit(&mut self, property: Property, next: String, cx: &mut Context<Self>) {
        let state = self.state(cx);
        match property {
            Property::Name | Property::Icon => {
                let limit = if property == Property::Name {
                    MAX_LOCAL_NAME
                } else {
                    MAX_LOCAL_ICON
                };
                if next.chars().count() > limit || self.local_busy(&state) {
                    return;
                }
                let current = |p| Self::confirmed(&state, &self.space_id, p).trim().to_owned();
                let (name, icon) = if property == Property::Name {
                    (next.clone(), current(Property::Icon))
                } else {
                    (current(Property::Name), next.clone())
                };
                let presentation =
                    (!name.is_empty() || !icon.is_empty()).then(|| SpaceLocalPresentation {
                        name: Some(name).filter(|n| !n.is_empty()),
                        icon: Some(icon).filter(|n| !n.is_empty()),
                    });
                let space_id = self.space_id.clone();
                let request = self.send(cx, |request_id| {
                    CoreCommand::App(AppCommand::UpdateNavigationPreference {
                        request_id,
                        update: NavigationPreferenceUpdate::SetSpacePresentation {
                            space_id,
                            presentation,
                        },
                    })
                });
                self.local = Some((
                    property,
                    Submission {
                        target: next,
                        request,
                        rejected: false,
                        prior_failure: None,
                    },
                ));
                match property {
                    Property::Name => self.name.editing = false,
                    _ => self.icon.editing = false,
                }
            }
            Property::Description => {
                let Some(settings) = state
                    .room_management
                    .settings
                    .as_ref()
                    .filter(|s| s.room_id == self.space_id)
                else {
                    return;
                };
                if !settings.permissions.can_change_topic || self.topic_pending(&state) {
                    return;
                }
                let target = Some(next).filter(|text| !text.is_empty());
                let (space_id, change) = (self.space_id.clone(), target.clone());
                let prior_failure = match &state.room_management.operation {
                    RoomManagementOperationState::Failed { request_id, .. } => Some(*request_id),
                    _ => None,
                };
                let request = self.send(cx, |request_id| {
                    CoreCommand::Room(RoomCommand::UpdateRoomSetting {
                        request_id,
                        room_id: space_id,
                        change: RoomSettingChange::Topic(change),
                    })
                });
                self.topic = Some(Submission {
                    target,
                    request,
                    rejected: false,
                    prior_failure,
                });
                self.editing_description = false;
            }
        }
        cx.notify();
    }

    fn local_busy(&self, state: &AppState) -> bool {
        self.local.as_ref().is_some_and(|(property, submission)| {
            !submission.rejected
                && local_status(
                    false,
                    &Self::confirmed(state, &self.space_id, *property),
                    &submission.target,
                ) == Status::Saving
        })
    }

    fn operation_of(&self, state: &AppState) -> Option<(RoomManagementOperationState, bool)> {
        match &state.room_management.operation {
            op @ RoomManagementOperationState::Pending {
                room_id, operation, ..
            } if *room_id == self.space_id
                && *operation == RoomManagementOperationKind::Settings =>
            {
                Some((op.clone(), true))
            }
            op @ RoomManagementOperationState::Failed {
                room_id, operation, ..
            } if *room_id == self.space_id
                && *operation == RoomManagementOperationKind::Settings =>
            {
                Some((op.clone(), false))
            }
            _ => None,
        }
    }

    fn topic_pending(&self, state: &AppState) -> bool {
        matches!(self.operation_of(state), Some((_, true)))
            || self
                .topic
                .as_ref()
                .is_some_and(|s| !s.rejected && !self.topic_settled(state, s))
    }

    fn topic_settled(&self, state: &AppState, submission: &Submission<Option<String>>) -> bool {
        state
            .room_management
            .settings
            .as_ref()
            .filter(|s| s.room_id == self.space_id)
            .is_some_and(|s| s.topic == submission.target)
    }

    /// The result of the description change, if it is this panel's.
    fn topic_status(&self, state: &AppState) -> Option<(Status, Option<OperationFailureKind>)> {
        let submission = self.topic.as_ref()?;
        let failure = match self.operation_of(state) {
            Some((
                RoomManagementOperationState::Failed {
                    request_id, kind, ..
                },
                false,
            )) if submission.prior_failure != Some(request_id) => Some(kind),
            _ => None,
        };
        if submission.rejected || failure.is_some() {
            return Some((Status::Failed, failure));
        }
        if self.topic_settled(state, submission) {
            Some((Status::Saved, None))
        } else {
            Some((Status::Saving, None))
        }
    }

    fn access_status(
        &self,
        state: &AppState,
        current: Option<RoomJoinRule>,
    ) -> Option<(Status, Option<OperationFailureKind>)> {
        let submission = self.access.as_ref()?;
        let failure = match self.operation_of(state) {
            Some((
                RoomManagementOperationState::Failed {
                    request_id, kind, ..
                },
                false,
            )) if submission.prior_failure != Some(request_id) => Some(kind),
            _ => None,
        };
        if submission.rejected || failure.is_some() {
            return Some((Status::Failed, failure));
        }
        if current == Some(submission.target.rule()) {
            Some((Status::Saved, None))
        } else {
            Some((Status::Saving, None))
        }
    }

    fn submit_access(&mut self, choice: Access, cx: &mut Context<Self>) {
        let state = self.state(cx);
        let prior_failure = match &state.room_management.operation {
            RoomManagementOperationState::Failed { request_id, .. } => Some(*request_id),
            _ => None,
        };
        let space_id = self.space_id.clone();
        let request = self.send(cx, |request_id| {
            CoreCommand::Room(RoomCommand::UpdateRoomSetting {
                request_id,
                room_id: space_id,
                change: RoomSettingChange::JoinRule(choice.rule()),
            })
        });
        self.access = Some(Submission {
            target: choice,
            request,
            rejected: false,
            prior_failure,
        });
        self.confirming = None;
        cx.notify();
    }

    /// #2780: set or clear this Space's local indexing override.
    fn set_indexing_disabled(&self, disabled: bool, cx: &mut Context<Self>) {
        let space_id = self.space_id.clone();
        self.send(cx, |request_id| {
            super::room_info::indexing_command(
                request_id,
                space_id,
                disabled.then_some(LocalIndexingOverride::Disable),
            )
        });
        cx.notify();
    }

    fn indexing_section(
        &self,
        space: &SpaceSummary,
        state: &AppState,
        cx: &mut Context<Self>,
    ) -> Div {
        let own = indexing_override_for(state, &space.space_id);
        let effective = effective_space_indexing_policy(state, &space.space_id);
        let disabled = own == Some(LocalIndexingOverride::Disable);
        let source = match &effective.source {
            LocalIndexingSource::Space { space_id } if *space_id != space.space_id => {
                let name = state
                    .spaces
                    .iter()
                    .find(|candidate| candidate.space_id == *space_id)
                    .map(|candidate| candidate.display_name.clone())
                    .unwrap_or_else(|| space_id.clone());
                Some(tf("indexing.spaceInheritedFromSpace", &[("space", &name)]))
            }
            _ if disabled => Some(t("indexing.spaceDisabledHint")),
            _ => Some(t("indexing.spaceDefaultHint")),
        };
        let effective_text = t(if effective.enabled {
            "indexing.effectiveEnabled"
        } else {
            "indexing.effectiveDisabled"
        });
        let this = cx.weak_entity();
        ui::section(t("indexing.spaceSection"), cx)
            .child(ui::fact(t("indexing.effectiveState"), effective_text, cx))
            .child(crate::settings::ui::switch_card(
                "space-indexing-disabled",
                Some("icons/search.svg"),
                t("indexing.spaceDisable"),
                None,
                disabled,
                false,
                move |checked, _, cx| {
                    let _ = this.update(cx, |this, cx| this.set_indexing_disabled(checked, cx));
                },
                cx,
            ))
            .when_some(source, |this, text| {
                this.child(ui::muted(text.clone(), cx).test_text(text))
            })
    }

    /// Suggests (or stops suggesting) a child room to the members.
    pub fn set_suggested(
        &mut self,
        child_room_id: String,
        suggested: bool,
        cx: &mut Context<Self>,
    ) {
        self.suggest_failed = None;
        let space_id = self.space_id.clone();
        self.send(cx, |request_id| {
            suggested_command(request_id, space_id, child_room_id, suggested)
        });
        cx.notify();
    }

    fn status_line(
        &self,
        status: Option<(Status, Option<OperationFailureKind>)>,
        failed_text: impl Fn(Option<OperationFailureKind>) -> SharedString,
        saving: &'static str,
        saved: &'static str,
        cx: &App,
    ) -> Option<Div> {
        let (status, failure) = status?;
        Some(match status {
            Status::Saving => ui::muted(t(saving), cx),
            Status::Saved => ui::muted(t(saved), cx),
            Status::Failed => ui::problem(failed_text(failure), cx),
        })
    }

    /// A bordered card around one property.
    fn card(&self, label: SharedString, cx: &App) -> Div {
        v_flex()
            .w_full()
            .min_w_0()
            .gap_1()
            .p_2()
            .rounded_md()
            .border_1()
            .border_color(cx.theme().border)
            .child(
                div()
                    .text_sm()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(label),
            )
    }

    /// The card of a device-local field: value and edit button, or the editor.
    fn local_card(&mut self, property: Property, state: &AppState, cx: &mut Context<Self>) -> Div {
        let (id, label, hint, edit, save, clear, limit) = match property {
            Property::Name => (
                "name",
                "space.localName",
                "space.localNameHint",
                "space.editLocalName",
                "space.saveLocalName",
                "space.clearLocalName",
                MAX_LOCAL_NAME,
            ),
            _ => (
                "icon",
                "space.localIcon",
                "space.localIconHint",
                "space.editLocalIcon",
                "space.saveLocalIcon",
                "space.clearLocalIcon",
                MAX_LOCAL_ICON,
            ),
        };
        let editor = if property == Property::Name {
            &self.name
        } else {
            &self.icon
        };
        let (editing, input) = (editor.editing, editor.input.clone());
        let confirmed = Self::confirmed(state, &self.space_id, property);
        let confirmed = confirmed.trim().to_owned();
        let busy = self.local_busy(state);
        let status = self
            .local
            .as_ref()
            .filter(|(field, _)| *field == property)
            .map(|(_, submission)| {
                (
                    local_status(submission.rejected, &confirmed, &submission.target),
                    None,
                )
            });
        let over = input.read(cx).value().chars().count() > limit;
        let body = if editing {
            v_flex().gap_2().child(Input::new(&input)).child(
                h_flex()
                    .flex_wrap()
                    .gap_2()
                    .child(
                        Button::new(SharedString::from(format!("space-{id}-save")))
                            .primary()
                            .small()
                            .label(t("settings.propertySave"))
                            .tooltip(t(save))
                            .disabled(busy || over)
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.save(property, window, cx)
                            })),
                    )
                    .child(
                        Button::new(SharedString::from(format!("space-{id}-cancel")))
                            .small()
                            .label(t("action.cancel"))
                            .on_click(
                                cx.listener(move |this, _, _, cx| this.cancel_edit(property, cx)),
                            ),
                    ),
            )
        } else {
            h_flex()
                .w_full()
                .min_w_0()
                .gap_2()
                .items_center()
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .text_sm()
                        .when(confirmed.is_empty(), |this| {
                            this.text_color(cx.theme().muted_foreground)
                                .child(t("space.nameUnset"))
                        })
                        .when(!confirmed.is_empty(), |this| this.child(confirmed.clone())),
                )
                .child(
                    Button::new(SharedString::from(format!("space-{id}-edit")))
                        .small()
                        .label(t("settings.propertyEdit"))
                        .tooltip(t(edit))
                        .disabled(busy)
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.begin_edit(property, window, cx)
                        })),
                )
                .when(!confirmed.is_empty(), |this| {
                    this.child(
                        Button::new(SharedString::from(format!("space-{id}-clear")))
                            .small()
                            .label(t("settings.propertyClear"))
                            .tooltip(t(clear))
                            .disabled(busy)
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.submit(property, String::new(), cx)
                            })),
                    )
                })
        };
        self.card(t(label), cx)
            .child(ui::muted(t(hint), cx))
            .child(body)
            .when_some(
                self.status_line(
                    status,
                    |_| t("space.localPresentationFailed"),
                    "settings.propertySaving",
                    "settings.propertySaved",
                    cx,
                ),
                |this, line| this.child(line),
            )
    }

    fn names(&mut self, space: &SpaceSummary, state: &AppState, cx: &mut Context<Self>) -> Div {
        let raw = space
            .raw_name
            .as_deref()
            .map(str::trim)
            .filter(|name| !name.is_empty());
        let matrix = self
            .card(t("space.canonicalName"), cx)
            .child(ui::muted(t("space.canonicalNameHint"), cx))
            .child(match raw {
                Some(name) => div().text_sm().child(name.to_owned()),
                None => div()
                    .text_sm()
                    .text_color(cx.theme().muted_foreground)
                    .child(t("space.nameUnset")),
            });
        ui::section(t("space.names"), cx)
            .child(matrix)
            .child(self.local_card(Property::Name, state, cx))
            .child(self.local_card(Property::Icon, state, cx))
    }

    fn description_card(&mut self, state: &AppState, cx: &mut Context<Self>) -> Div {
        let settings = state
            .room_management
            .settings
            .as_ref()
            .filter(|s| s.room_id == self.space_id);
        let can_edit = settings.is_some_and(|s| s.permissions.can_change_topic);
        let busy = self.topic_pending(state);
        let topic = settings.and_then(|s| s.topic.clone()).unwrap_or_default();
        let status = self.topic_status(state);
        let body = if self.editing_description {
            v_flex()
                .gap_2()
                .child(Textarea::new(&self.description))
                .child(
                    h_flex()
                        .flex_wrap()
                        .gap_2()
                        .child(
                            Button::new("space-description-save")
                                .primary()
                                .small()
                                .label(t("settings.propertySave"))
                                .tooltip(t("space.saveDescription"))
                                .disabled(busy)
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.save(Property::Description, window, cx)
                                })),
                        )
                        .child(
                            Button::new("space-description-cancel")
                                .small()
                                .label(t("action.cancel"))
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.cancel_edit(Property::Description, cx)
                                })),
                        ),
                )
        } else {
            v_flex()
                .gap_2()
                .child(
                    div()
                        .w_full()
                        .min_w_0()
                        .text_sm()
                        .when(topic.is_empty(), |this| {
                            this.text_color(cx.theme().muted_foreground).child(t(
                                if settings.is_some() {
                                    "space.noDescription"
                                } else {
                                    "space.descriptionLoading"
                                },
                            ))
                        })
                        .when(!topic.is_empty(), |this| this.child(topic.clone())),
                )
                .when(can_edit, |this| {
                    this.child(
                        h_flex()
                            .flex_wrap()
                            .gap_2()
                            .child(
                                Button::new("space-description-edit")
                                    .small()
                                    .label(t("settings.propertyEdit"))
                                    .tooltip(t("space.editDescription"))
                                    .disabled(busy)
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.begin_edit(Property::Description, window, cx)
                                    })),
                            )
                            .when(!topic.is_empty(), |this| {
                                this.child(
                                    Button::new("space-description-clear")
                                        .small()
                                        .label(t("settings.propertyClear"))
                                        .tooltip(t("space.clearDescription"))
                                        .disabled(busy)
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.submit(Property::Description, String::new(), cx)
                                        })),
                                )
                            }),
                    )
                })
        };
        self.card(t("space.description"), cx)
            .child(ui::muted(t("space.descriptionShared"), cx))
            .child(body)
            .when(settings.is_some() && !can_edit, |this| {
                this.child(ui::muted(t("space.descriptionNoPermission"), cx))
            })
            .when_some(
                self.status_line(
                    status,
                    |kind| match kind {
                        Some(kind) => failure_text(kind),
                        None => failure_text(OperationFailureKind::Sdk),
                    },
                    "settings.propertySaving",
                    "settings.propertySaved",
                    cx,
                ),
                |this, line| this.child(line),
            )
    }

    fn access_section(
        &mut self,
        space: &SpaceSummary,
        state: &AppState,
        cx: &mut Context<Self>,
    ) -> Div {
        let settings = state
            .room_management
            .settings
            .as_ref()
            .filter(|s| s.room_id == space.space_id);
        let current = settings.map(|s| s.join_rule).or(space.join_rule);
        let can_change = settings.is_some_and(|s| s.permissions.can_change_join_rule);
        let status = self.access_status(state, current);
        let pending = matches!(status, Some((Status::Saving, _)));
        let choices: Vec<Access> = [Access::Public, Access::Invite]
            .into_iter()
            .filter(|choice| Some(choice.rule()) != current)
            .collect();
        let confirming = self.confirming;
        let actions = match (current, settings, can_change) {
            (None, ..) => None,
            (Some(_), None, _) => Some(ui::muted(t("space.accessCheckingPermission"), cx)),
            (Some(_), Some(_), false) => Some(ui::muted(t("space.accessNoPermission"), cx)),
            (Some(rule), Some(_), true) => Some(match confirming {
                Some(choice) => v_flex()
                    .gap_2()
                    .child(div().text_sm().child(t(match choice {
                        Access::Public => "space.accessConfirmPublic",
                        Access::Invite => "space.accessConfirmPrivate",
                    })))
                    .when(
                        !matches!(rule, RoomJoinRule::Public | RoomJoinRule::Invite),
                        |this| {
                            this.child(div().text_sm().child(tf(
                                "space.accessReplacesRule",
                                &[("rule", &t(rule_name_id(rule)))],
                            )))
                        },
                    )
                    .child(
                        h_flex()
                            .flex_wrap()
                            .gap_2()
                            .child(
                                Button::new("space-access-confirm")
                                    .primary()
                                    .small()
                                    .label(t(choice.label()))
                                    .disabled(pending)
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.submit_access(choice, cx)
                                    })),
                            )
                            .child(
                                Button::new("space-access-cancel")
                                    .small()
                                    .label(t("action.cancel"))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.confirming = None;
                                        cx.notify();
                                    })),
                            ),
                    ),
                None => h_flex()
                    .flex_wrap()
                    .gap_2()
                    .children(choices.iter().map(|choice| {
                        let choice = *choice;
                        Button::new(SharedString::from(format!("space-access-{choice:?}")))
                            .small()
                            .label(t(choice.label()))
                            .disabled(pending)
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.confirming = Some(choice);
                                cx.notify();
                            }))
                    })),
            }),
        };
        let status_line = self.status_line(
            status,
            |kind| {
                t(if kind == Some(OperationFailureKind::Forbidden) {
                    "space.accessForbidden"
                } else {
                    "space.accessFailed"
                })
            },
            "space.accessSaving",
            "space.accessSaved",
            cx,
        );
        ui::section(t("space.access"), cx)
            .child(ui::muted(t("space.accessScope"), cx))
            .child(
                self.card(t("space.accessCurrent"), cx)
                    .child(
                        div()
                            .text_sm()
                            .font_weight(FontWeight::BOLD)
                            .child(match current {
                                Some(rule) => t(access_mode_id(rule)),
                                None => t("space.accessLoading"),
                            }),
                    )
                    .when_some(actions, |this, actions| this.child(actions))
                    .when_some(status_line, |this, line| this.child(line)),
            )
    }

    /// The suggest checkbox of a child, when Core lets this account edit it.
    fn suggest_toggle(
        &self,
        child: &SpaceChildSummary,
        label: &str,
        space_name: &str,
        state: &AppState,
        cx: &mut Context<Self>,
    ) -> Option<Div> {
        if !state.space_children.can_edit_suggested
            || state.space_children.selected_space_id.as_deref() != Some(self.space_id.as_str())
        {
            return None;
        }
        let edit = &state.space_children.suggested_edit;
        let saving = matches!(edit, SpaceChildSuggestedEditState::Saving { .. });
        let this_saving = matches!(
            edit,
            SpaceChildSuggestedEditState::Saving { child_room_id, .. } if *child_room_id == child.room_id
        );
        let checked = match edit {
            SpaceChildSuggestedEditState::Saving {
                child_room_id,
                suggested,
                ..
            } if *child_room_id == child.room_id => *suggested,
            _ => child.suggested,
        };
        let failure = match edit {
            SpaceChildSuggestedEditState::Failed {
                child_room_id,
                failure,
                ..
            } if *child_room_id == child.room_id => Some(*failure),
            _ => None,
        };
        let room_id = child.room_id.clone();
        let _ = label;
        Some(
            v_flex()
                .gap_1()
                .child(
                    Checkbox::new(SharedString::from(format!("suggest-{}", child.room_id)))
                        .label(tf("space.suggestToMembers", &[("space", space_name)]))
                        .checked(checked)
                        .disabled(saving)
                        .on_click(cx.listener(move |this, value: &bool, _, cx| {
                            this.set_suggested(room_id.clone(), *value, cx)
                        })),
                )
                .when(this_saving, |this| {
                    this.child(ui::muted(t("space.suggestSaving"), cx))
                })
                .when_some(failure, |this, kind| {
                    this.child(ui::problem(
                        tf("space.suggestFailed", &[("reason", &failure_text(kind))]),
                        cx,
                    ))
                }),
        )
    }

    fn rooms(&mut self, space: &SpaceSummary, state: &AppState, cx: &mut Context<Self>) -> Div {
        let space_name = if space.display_name.is_empty() {
            space.space_id.clone()
        } else {
            space.display_name.clone()
        };
        let children = children_of(state, &space.space_id);
        let mut section = ui::section(t("workspace.rooms"), cx);
        for room in joined_children(state, space) {
            let unread = room_activity_unread_count(room);
            let toggle = children
                .iter()
                .find(|child| child.room_id == room.room_id)
                .and_then(|child| {
                    self.suggest_toggle(child, &room.display_name, &space_name, state, cx)
                });
            section = section.child(
                v_flex()
                    .w_full()
                    .min_w_0()
                    .gap_1()
                    .child(div().text_sm().truncate().child(room.display_name.clone()))
                    .child(
                        div()
                            .text_xs()
                            .truncate()
                            .text_color(cx.theme().muted_foreground)
                            .child(if unread > 0 {
                                tf("room.unreadCount", &[("count", &unread.to_string())])
                            } else {
                                room.room_id.clone().into()
                            }),
                    )
                    .when_some(toggle, |this, toggle| this.child(toggle)),
            );
        }
        for child in outside_children(state, space) {
            let label = child_label(child);
            let toggle = self.suggest_toggle(child, &label, &space_name, state, cx);
            let action = if child.membership == SpaceChildMembership::Invited {
                let room_id = child.room_id.clone();
                Some(
                    Button::new(SharedString::from(format!(
                        "space-accept-{}",
                        child.room_id
                    )))
                    .small()
                    .label(t("invite.accept"))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        let room_id = room_id.clone();
                        dispatch(&this.store, cx, "accept the invite", |request_id| {
                            CoreCommand::Room(RoomCommand::AcceptInvite {
                                request_id,
                                room_id,
                            })
                        });
                    })),
                )
            } else if child.can_join {
                let room_id = child.room_id.clone();
                Some(
                    Button::new(SharedString::from(format!("space-join-{}", child.room_id)))
                        .small()
                        .label(t("directory.join"))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            let room_id = room_id.clone();
                            dispatch(&this.store, cx, "join the room", |request_id| {
                                CoreCommand::Room(RoomCommand::JoinRoom {
                                    request_id,
                                    room_id,
                                })
                            });
                        })),
                )
            } else {
                None
            };
            let topic = child
                .topic
                .clone()
                .filter(|topic| child.is_space && !topic.trim().is_empty());
            section = section.child(
                v_flex()
                    .w_full()
                    .min_w_0()
                    .gap_1()
                    .child(div().text_sm().truncate().child(label))
                    .when_some(topic, |this, topic| {
                        this.child(
                            div()
                                .text_xs()
                                .text_color(cx.theme().muted_foreground)
                                .child(topic),
                        )
                    })
                    .child(
                        h_flex()
                            .flex_wrap()
                            .gap_2()
                            .items_center()
                            .child(
                                div()
                                    .px_2()
                                    .rounded_full()
                                    .border_1()
                                    .border_color(cx.theme().border)
                                    .text_xs()
                                    .child(t(membership_id(child.membership))),
                            )
                            .when_some(action, |this, button| this.child(button)),
                    )
                    .when_some(toggle, |this, toggle| this.child(toggle)),
            );
        }
        section
    }

    fn entry(
        &self,
        id: &'static str,
        icon: &'static str,
        label: SharedString,
        enabled: bool,
        cx: &App,
    ) -> Stateful<Div> {
        ui::list_row(id, false, cx)
            .when(!enabled, |this| this.opacity(0.5).cursor_default())
            .child(Icon::empty().path(icon).size_4())
            .child(ui::label(label))
    }
}

impl Render for SpaceInfoPanel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let state = self.state(cx);
        let Some(space) = space_of(&state, &self.space_id).cloned() else {
            return body_scrolled("space-info", &self.scroll, |body| {
                body.child(ui::note(t("space.allRooms"), cx))
            });
        };
        let local_name = Self::confirmed(&state, &space.space_id, Property::Name);
        let title = if local_name.trim().is_empty() {
            space.display_name.clone()
        } else {
            local_name.trim().to_owned()
        };
        let loaded = state
            .room_management
            .settings
            .as_ref()
            .filter(|s| s.room_id == space.space_id);
        let tile = |label: SharedString, value: String, cx: &App| {
            v_flex()
                .flex_1()
                .min_w_0()
                .gap_1()
                .p_2()
                .rounded_md()
                .border_1()
                .border_color(cx.theme().border)
                .child(
                    div()
                        .text_xs()
                        .truncate()
                        .text_color(cx.theme().muted_foreground)
                        .child(label),
                )
                .child(div().text_lg().font_weight(FontWeight::BOLD).child(value))
        };
        let unread = unread_total(&state, &space.space_id);
        let header = v_flex()
            .w_full()
            .min_w_0()
            .gap_1()
            .child(
                div()
                    .text_lg()
                    .font_weight(FontWeight::BOLD)
                    .child(title.clone()),
            )
            .child(
                div()
                    .text_xs()
                    .truncate()
                    .text_color(cx.theme().muted_foreground)
                    .child(space.space_id.clone()),
            )
            .child(self.picture.clone());
        let tiles = h_flex()
            .w_full()
            .min_w_0()
            .gap_2()
            .child(tile(
                t("workspace.rooms"),
                room_count(&state, &space).to_string(),
                cx,
            ))
            .child(tile(
                t("room.members"),
                loaded.map_or("-".to_owned(), |s| s.members.len().to_string()),
                cx,
            ))
            .child(tile(t("room.unread"), unread.to_string(), cx));
        let names = self.names(&space, &state, cx);
        let description = self.description_card(&state, cx);
        let access = self.access_section(&space, &state, cx);
        let indexing = self.indexing_section(&space, &state, cx);
        let rooms = self.rooms(&space, &state, cx);
        let preferences = ui::section(t("space.spacePreferences"), cx)
            .child(ui::fact(
                t("space.roomMembership"),
                t("space.childRooms"),
                cx,
            ))
            .child(ui::fact(
                t("space.directMessages"),
                t("room.globalDmList"),
                cx,
            ))
            .child(ui::fact(
                t("room.unread"),
                if unread > 0 {
                    tf("room.unreadCount", &[("count", &unread.to_string())])
                } else {
                    t("space.noUnread")
                },
                cx,
            ));
        let target = HistoryExportTarget::Space {
            space_id: space.space_id.clone(),
            name: space.display_name.clone(),
        };
        let export_store = self.store.clone();
        let export = ui::section(t("historyExport.spaceSection"), cx)
            .child(
                Button::new("history-export")
                    .icon(Icon::empty().path("icons/download.svg"))
                    .label(t("historyExport.open"))
                    .on_click(move |_, window, cx| {
                        open_history_export(export_store.clone(), target.clone(), window, cx)
                    }),
            )
            .child(ui::muted(t("historyExport.spaceHint"), cx));
        let (scroll, space_id) = (self.scroll.clone(), space.space_id.clone());
        let entries = v_flex()
            .w_full()
            .gap_1()
            .child(
                self.entry(
                    "space-entry-access",
                    "icons/settings.svg",
                    t("space.access"),
                    true,
                    cx,
                )
                .on_click(move |_, _, _| scroll.scroll_to_item(ACCESS_CHILD)),
            )
            .child({
                let space_id = space_id.clone();
                self.entry(
                    "space-entry-members",
                    "icons/users.svg",
                    t("room.members"),
                    true,
                    cx,
                )
                .on_click(move |_, _, cx| {
                    panels::open(
                        Panel::People {
                            room_id: space_id.clone(),
                        },
                        cx,
                    )
                })
            })
            .child({
                let space_id = space_id.clone();
                self.entry(
                    "space-entry-invite",
                    "icons/user-plus.svg",
                    t("space.invite"),
                    true,
                    cx,
                )
                .on_click(move |_, _, cx| {
                    panels::open(
                        Panel::Invite {
                            room_id: space_id.clone(),
                        },
                        cx,
                    )
                })
            })
            .child({
                let space_id = space_id.clone();
                self.entry(
                    "space-entry-files",
                    "icons/file-text.svg",
                    t("room.files"),
                    true,
                    cx,
                )
                .on_click(move |_, _, cx| {
                    panels::open(
                        Panel::Files {
                            room_id: space_id.clone(),
                        },
                        cx,
                    )
                })
            });
        body_scrolled("space-info", &self.scroll, |body| {
            body.child(header)
                .child(tiles)
                .child(names)
                .child(description)
                .child(access)
                .child(indexing)
                .child(rooms)
                .child(preferences)
                .child(export)
                .child(entries)
        })
    }
}
