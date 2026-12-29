//! Creating a room or a space, as the shipped client's create dialog.
//!
//! Who may join, earlier messages and the address are edited in Core's access
//! draft of this dialog's session; Core's preview says what Create would
//! submit and whether it is allowed. The address is checked against the
//! homeserver by Core after a short pause in typing.

use std::{
    collections::HashMap,
    sync::atomic::{AtomicU64, Ordering},
    time::Duration,
};

use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    base::TestTextExt as _,
    component::{
        ActiveTheme as _, Disableable as _, Sizable as _, WindowExt as _,
        button::{Button, ButtonVariants as _},
        checkbox::Checkbox,
        dialog::DialogId,
        h_flex,
        input::{Input, InputEvent, InputState},
        notification::Notification,
        radio::RadioGroup,
        scroll::ScrollableElement as _,
        v_flex,
    },
    *,
};
use koushi_gpui_bridge::{
    protocol::{
        CoreCommand, CoreEvent, CoreFailure, CreateRoomOptions, CreateRoomParentSpace,
        CreateRoomVisibility, RequestId, RoomAccessDraftCommand, RoomCommand, RoomEvent,
        RoomFailureKind,
    },
    state::{
        AppState, BasicOperationState, CreateRoomAccessPreview, CreateRoomAccessPreviewInput,
        CreateRoomAccessRejection, CreateRoomAccessSeed, OperationFailureKind,
        RoomAccessDraftScope, RoomAccessOutcomeLine, RoomAccessPolicy, RoomAddressAvailability,
        RoomAddressAvailabilityState, RoomAddressError, RoomAddressPreview, RoomHistoryVisibility,
        RoomJoinRule, SessionState, SpaceChildLinkOutcome, compose_sidebar_for_state,
    },
};

use crate::{
    i18n::{t, tf},
    sidebar::dispatch,
    store::{Store, StoreEvent},
    ui,
};

/// Distinct editor lifetimes: Core rejects commands of a retired session.
static SESSIONS: AtomicU64 = AtomicU64::new(1);

/// How long the address rests before Core is asked whether it is free.
const CHECK_DELAY: Duration = Duration::from_millis(400);

const ROOM_ADDRESS_ABOUT_URL: &str = "https://matrix.org/docs/chat_basics/public-rooms/";

/// Details of a submit-time room-address collision (`RoomFailureKind::AliasInUse`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AddressConflict {
    pub localpart: String,
    pub full_address: String,
    pub server: String,
    pub room_name: String,
}

/// The inline conflict explanation shown when creating a room fails with `AliasInUse`.
pub fn address_conflict_text(conflict: &AddressConflict) -> SharedString {
    let room_name = conflict.room_name.trim();
    if room_name.is_empty() {
        tf(
            "dialog.roomAddressInUseUnnamed",
            &[
                ("fullAddress", &conflict.full_address),
                ("server", &conflict.server),
            ],
        )
    } else {
        tf(
            "dialog.roomAddressInUse",
            &[
                ("fullAddress", &conflict.full_address),
                ("server", &conflict.server),
                ("roomName", room_name),
            ],
        )
    }
}

/// The modal body shown when a room was created inside a Space, but linking it
/// to the parent Space failed.
pub fn created_link_failed_text(
    room_name: &str,
    space_name: &str,
    reason: OperationFailureKind,
) -> SharedString {
    let trimmed = room_name.trim();
    match (trimmed.is_empty(), reason) {
        (true, OperationFailureKind::Forbidden) => tf(
            "spaceAddRooms.createdLinkFailedForbiddenUnnamed",
            &[("spaceName", space_name)],
        ),
        (true, other) => tf(
            "spaceAddRooms.createdLinkFailedUnnamed",
            &[
                ("spaceName", space_name),
                ("reason", &crate::explore::failure_text(other)),
            ],
        ),
        (false, OperationFailureKind::Forbidden) => tf(
            "spaceAddRooms.createdLinkFailedForbidden",
            &[("roomName", trimmed), ("spaceName", space_name)],
        ),
        (false, other) => tf(
            "spaceAddRooms.createdLinkFailed",
            &[
                ("roomName", trimmed),
                ("spaceName", space_name),
                ("reason", &crate::explore::failure_text(other)),
            ],
        ),
    }
}

/// Opens the post-create Space-link failure modal.
pub fn open_created_link_failed(
    store: Entity<Store>,
    space_id: String,
    space_name: String,
    room_name: String,
    reason: OperationFailureKind,
    window: &mut Window,
    cx: &mut App,
) {
    let view = cx.new(|_| CreatedLinkFailedDialog {
        store,
        space_id,
        space_name,
        room_name,
        reason,
    });
    let title = t("spaceAddRooms.createdLinkFailedTitle");
    window.open_dialog(cx, move |dialog, _, _| {
        dialog
            .title(div().child(title.clone()).test_text(title.clone()))
            .w(px(440.))
            .on_ok(|_, _, _| false)
            .child(view.clone())
    });
}

struct CreatedLinkFailedDialog {
    store: Entity<Store>,
    space_id: String,
    space_name: String,
    room_name: String,
    reason: OperationFailureKind,
}

impl Render for CreatedLinkFailedDialog {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let store = self.store.clone();
        let space_id = self.space_id.clone();
        let body = created_link_failed_text(&self.room_name, &self.space_name, self.reason);
        v_flex()
            .w_full()
            .min_w_0()
            .gap_4()
            .child(
                div()
                    .text_sm()
                    .text_color(cx.theme().foreground)
                    .child(body.clone())
                    .test_text(body),
            )
            .child(
                h_flex()
                    .justify_end()
                    .gap_2()
                    .child(
                        Button::new("created-link-failed-done")
                            .label(t("action.done"))
                            .on_click(|_, window, cx| crate::ui::close_dialog(window, cx)),
                    )
                    .child(
                        Button::new("created-link-failed-add-existing")
                            .primary()
                            .label(t("spaceAddRooms.action"))
                            .on_click(move |_, window, cx| {
                                let (store, space_id) = (store.clone(), space_id.clone());
                                crate::ui::close_dialog(window, cx);
                                window.defer(cx, move |window, cx| {
                                    crate::spaces::open_add_existing(store, space_id, window, cx)
                                });
                            }),
                    ),
            )
    }
}

struct PendingCreate {
    request_id: RequestId,
    room_name: String,
    parent: Option<(String, String)>,
    alias_localpart: Option<String>,
    full_alias: Option<String>,
    server: String,
    created_room_id: Option<String>,
    saw_creating: bool,
    lagged: bool,
}

/// Holds in-flight create trackers so closing the dialog via Cancel never
/// drops creation failures or post-create Space-link failures.
#[derive(Default)]
struct PendingCreateRegistry {
    trackers: HashMap<RequestId, Entity<PendingCreateTracker>>,
}

impl Global for PendingCreateRegistry {}

fn register_pending_create(
    request_id: RequestId,
    tracker: Entity<PendingCreateTracker>,
    cx: &mut App,
) {
    if !cx.has_global::<PendingCreateRegistry>() {
        cx.set_global(PendingCreateRegistry::default());
    }
    cx.global_mut::<PendingCreateRegistry>()
        .trackers
        .insert(request_id, tracker);
}

fn unregister_pending_create(request_id: RequestId, cx: &mut App) {
    if cx.has_global::<PendingCreateRegistry>() {
        cx.global_mut::<PendingCreateRegistry>()
            .trackers
            .remove(&request_id);
    }
}

fn push_failure_notification(failure: &CoreFailure, window: &mut Window, cx: &mut App) {
    let text = crate::failure::failure_text(failure);
    window.push_notification(
        Notification::new().content(move |_, _, _| {
            div()
                .text_sm()
                .line_height(rems(1.25))
                .child(text.clone())
                .test_text(text.clone())
                .into_any_element()
        }),
        cx,
    );
}

fn is_creating_request(state: &AppState, request_id: u64) -> bool {
    matches!(
        state.basic_operation,
        BasicOperationState::CreatingRoom {
            request_id: pending,
            ..
        } if pending == request_id
    )
}

fn is_creating_in_store_or_snapshot(store: &Entity<Store>, request_id: u64, cx: &App) -> bool {
    let store = store.read(cx);
    is_creating_request(store.state(), request_id)
        || is_creating_request(&store.bridge().snapshot(), request_id)
}

struct PendingCreateTracker {
    store: Entity<Store>,
    pending: Option<PendingCreate>,
    dialog: WeakEntity<CreateRoomDialog>,
    dialog_id: Option<DialogId>,
    _subscriptions: Vec<Subscription>,
}

impl PendingCreateTracker {
    fn start(
        store: Entity<Store>,
        mut pending: PendingCreate,
        dialog: WeakEntity<CreateRoomDialog>,
        dialog_id: Option<DialogId>,
        window: &mut Window,
        cx: &mut App,
    ) {
        let request_id = pending.request_id;
        pending.saw_creating = is_creating_in_store_or_snapshot(&store, request_id.sequence, cx);
        let tracker = cx.new(|cx| {
            let subscriptions = vec![
                cx.observe_in(&store, window, |this: &mut Self, _, window, cx| {
                    this.on_state_change(window, cx)
                }),
                cx.subscribe_in(&store, window, |this: &mut Self, _, event, window, cx| {
                    this.on_store_event(event, window, cx)
                }),
            ];
            Self {
                store,
                pending: Some(pending),
                dialog,
                dialog_id,
                _subscriptions: subscriptions,
            }
        });
        register_pending_create(request_id, tracker, cx);
    }

    fn finish_dialog_close(&self, request_id: RequestId, window: &mut Window, cx: &mut App) {
        if let Some(dialog) = self.dialog.upgrade() {
            let dialog_id = dialog.update(cx, |dialog, cx| {
                dialog.clear_pending(request_id, cx);
                dialog.dialog_id.or(self.dialog_id)
            });
            if let Some(id) = dialog_id {
                crate::assistants::step_aside(window, cx);
                window.close_dialog_by_id(id, cx);
            } else {
                crate::ui::close_dialog(window, cx);
            }
        }
    }

    fn on_state_change(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(pending) = self.pending.as_mut() else {
            return;
        };
        let req_seq = pending.request_id.sequence;
        let creating = is_creating_request(self.store.read(cx).state(), req_seq);
        if creating {
            pending.saw_creating = true;
        }
        if pending.created_room_id.is_some() {
            self.try_settle_created(window, cx);
        } else if pending.lagged && !creating {
            self.settle_after_lag(window, cx);
        }
    }

    fn on_store_event(&mut self, event: &StoreEvent, window: &mut Window, cx: &mut Context<Self>) {
        match event {
            StoreEvent::Core(CoreEvent::Room(RoomEvent::RoomCreated {
                request_id,
                room_id,
            })) if self
                .pending
                .as_ref()
                .is_some_and(|pending| pending.request_id == *request_id) =>
            {
                if let Some(pending) = self.pending.as_mut() {
                    pending.created_room_id = Some(room_id.clone());
                }
                self.try_settle_created(window, cx);
            }
            StoreEvent::Failed {
                request_id,
                failure,
            } if self
                .pending
                .as_ref()
                .is_some_and(|pending| pending.request_id == *request_id) =>
            {
                let Some(pending) = self.pending.take() else {
                    return;
                };
                unregister_pending_create(pending.request_id, cx);
                if let Some(dialog) = self.dialog.upgrade() {
                    if matches!(
                        failure,
                        CoreFailure::RoomOperationFailed {
                            kind: RoomFailureKind::AliasInUse
                        }
                    ) {
                        dialog.update(cx, |dialog, cx| {
                            dialog.handle_alias_in_use(pending, window, cx)
                        });
                    } else {
                        dialog.update(cx, |dialog, cx| {
                            dialog.clear_pending(pending.request_id, cx);
                        });
                        push_failure_notification(failure, window, cx);
                    }
                } else {
                    push_failure_notification(failure, window, cx);
                }
            }
            StoreEvent::Lagged => {
                let Some(pending) = self.pending.as_mut() else {
                    return;
                };
                pending.lagged = true;
                let req_seq = pending.request_id.sequence;
                if pending.created_room_id.is_some() {
                    self.try_settle_created(window, cx);
                    if let Some(pending) = self.pending.as_ref()
                        && !is_creating_in_store_or_snapshot(
                            &self.store,
                            pending.request_id.sequence,
                            cx,
                        )
                    {
                        let Some(pending) = self.pending.take() else {
                            return;
                        };
                        unregister_pending_create(pending.request_id, cx);
                        self.finish_dialog_close(pending.request_id, window, cx);
                    }
                } else if is_creating_in_store_or_snapshot(&self.store, req_seq, cx) {
                    pending.saw_creating = true;
                } else {
                    self.settle_after_lag(window, cx);
                }
            }
            _ => {}
        }
    }

    fn try_settle_created(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (req_seq, saw_creating, link_outcome) = {
            let Some(pending) = self.pending.as_mut() else {
                return;
            };
            let Some(room_id) = pending.created_room_id.as_deref() else {
                return;
            };
            let req_seq = pending.request_id.sequence;
            if is_creating_in_store_or_snapshot(&self.store, req_seq, cx) {
                pending.saw_creating = true;
            }
            let outcome = pending
                .parent
                .as_ref()
                .map(|(space_id, _)| space_link_outcome(&self.store, space_id, room_id, cx));
            (req_seq, pending.saw_creating, outcome)
        };

        let link_failure = match link_outcome {
            // Room created outside a Space: no parent-Space link to wait for.
            None => None,
            // Core recorded the parent-Space link outcome for this room.
            Some(Some(SpaceChildLinkOutcome::Failed { reason })) => Some(reason),
            Some(Some(SpaceChildLinkOutcome::Linked)) => None,
            // RoomCreated arrived before the snapshot carrying SpaceChildLinkSettled:
            // wait until the link entry appears, or until a previously observed
            // CreatingRoom operation for this request settles without one.
            Some(None) => {
                if saw_creating && !is_creating_in_store_or_snapshot(&self.store, req_seq, cx) {
                    None
                } else {
                    return;
                }
            }
        };

        let Some(pending) = self.pending.take() else {
            return;
        };
        unregister_pending_create(pending.request_id, cx);
        self.finish_dialog_close(pending.request_id, window, cx);
        if let (Some((space_id, space_name)), Some(reason)) = (pending.parent, link_failure) {
            let store = self.store.clone();
            let room_name = pending.room_name;
            window.defer(cx, move |window, cx| {
                open_created_link_failed(store, space_id, space_name, room_name, reason, window, cx)
            });
        }
    }

    fn settle_after_lag(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(pending) = self.pending.take() else {
            return;
        };
        unregister_pending_create(pending.request_id, cx);
        let recovered_outcome = pending.parent.as_ref().and_then(|(space_id, _)| {
            space_link_outcome_by_request(&self.store, space_id, pending.request_id.sequence, cx)
        });
        match recovered_outcome {
            Some(SpaceChildLinkOutcome::Failed { reason }) => {
                self.finish_dialog_close(pending.request_id, window, cx);
                if let Some((space_id, space_name)) = pending.parent {
                    let store = self.store.clone();
                    let room_name = pending.room_name;
                    window.defer(cx, move |window, cx| {
                        open_created_link_failed(
                            store, space_id, space_name, room_name, reason, window, cx,
                        )
                    });
                }
            }
            Some(SpaceChildLinkOutcome::Linked) => {
                self.finish_dialog_close(pending.request_id, window, cx);
            }
            None => {
                if let Some(dialog) = self.dialog.upgrade() {
                    dialog.update(cx, |dialog, cx| {
                        dialog.clear_pending(pending.request_id, cx);
                    });
                }
            }
        }
    }
}

pub fn open_create_room(store: Entity<Store>, window: &mut Window, cx: &mut App) {
    let view = cx.new(|cx| CreateRoomDialog::new(store, window, cx));
    let id = open(t("dialog.createRoomTitle"), view.clone(), 520., window, cx);
    view.update(cx, |dialog, _| dialog.dialog_id = Some(id));
}

/// A space needs only its name.
pub fn open_create_space(store: Entity<Store>, window: &mut Window, cx: &mut App) {
    let view = cx.new(|cx| CreateSpaceDialog::new(store, window, cx));
    open(t("dialog.createSpaceTitle"), view, 420., window, cx);
}

fn open<V: Render + 'static>(
    title: SharedString,
    view: Entity<V>,
    width: f32,
    window: &mut Window,
    cx: &mut App,
) -> DialogId {
    window.open_dialog(cx, move |dialog, _, _| {
        dialog
            .title(title.clone())
            .w(px(width))
            .on_ok(|_, _, _| false)
            .child(view.clone())
    })
}

fn line(line: &RoomAccessOutcomeLine) -> SharedString {
    match line.substitutions.first() {
        Some(space) => tf(&line.message_id, &[("space", space)]),
        None => t(&line.message_id),
    }
}

fn rejection_text(rejection: CreateRoomAccessRejection) -> SharedString {
    t(match rejection {
        CreateRoomAccessRejection::PublicWithRestrictedAccess => {
            "room.accessRejectionPublicWithRestrictedAccess"
        }
        CreateRoomAccessRejection::ExplicitPolicyWithInvitedOnly => {
            "room.accessRejectionExplicitPolicyWithInvitedOnly"
        }
        CreateRoomAccessRejection::EmptyAccessTargets => "room.accessRejectionEmptyAccessTargets",
        CreateRoomAccessRejection::PublicWithInvitedOnly => {
            "room.accessRejectionPublicWithInvitedOnly"
        }
    })
}

/// One choice of "who can join".
struct Choice {
    rule: RoomJoinRule,
    label: SharedString,
    hint: Option<SharedString>,
}

/// The choices Core offers: membership only inside a space, asking to join
/// where Core says the room can be created to allow it.
fn choices(space: Option<&str>, preview: Option<&CreateRoomAccessPreview>) -> Vec<Choice> {
    let mut out = Vec::new();
    if let Some(space) = space {
        out.push(Choice {
            rule: RoomJoinRule::Restricted,
            label: tf("dialog.createJoinSpaceMembers", &[("spaceName", space)]),
            hint: None,
        });
        if preview.is_some_and(|p| p.knock_restricted_available) {
            out.push(Choice {
                rule: RoomJoinRule::KnockRestricted,
                label: tf("dialog.createJoinKnockRestricted", &[("spaceName", space)]),
                hint: None,
            });
        }
    } else if preview.is_some_and(|p| p.knock_available) {
        out.push(Choice {
            rule: RoomJoinRule::Knock,
            label: t("dialog.createJoinKnock"),
            hint: Some(t("dialog.createJoinKnockHint")),
        });
    }
    out.push(Choice {
        rule: RoomJoinRule::Invite,
        label: t("dialog.createJoinInvite"),
        hint: None,
    });
    out.push(Choice {
        rule: RoomJoinRule::Public,
        label: t("dialog.createJoinPublic"),
        hint: Some(t("dialog.createJoinPublicHint")),
    });
    out
}

/// The command that opens the access editor of a create session.
fn open_command(
    session_id: u64,
    visibility: CreateRoomVisibility,
    parent: Option<String>,
) -> RoomAccessDraftCommand {
    RoomAccessDraftCommand::Open {
        scope: RoomAccessDraftScope::Create { session_id },
        create: Some(CreateRoomAccessSeed {
            visibility,
            invited_only: false,
            parent_space_id: parent,
            address_suffix: None,
        }),
    }
}

pub struct CreateRoomDialog {
    store: Entity<Store>,
    dialog_id: Option<DialogId>,
    session: u64,
    parent: Option<String>,
    name: Entity<InputState>,
    topic: Entity<InputState>,
    alias: Entity<InputState>,
    visibility: CreateRoomVisibility,
    encrypted: bool,
    /// The alias field is shown instead of just the address.
    editing_address: bool,
    /// The alias the user typed; `None` keeps Core's default address.
    manual_alias: Option<String>,
    /// The address last handed to Core's availability check.
    checked: Option<String>,
    check_generation: u64,
    pending_create: Option<RequestId>,
    address_conflict: Option<AddressConflict>,
    focus_pending: bool,
    _subscriptions: Vec<Subscription>,
}

impl CreateRoomDialog {
    pub fn new(store: Entity<Store>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let state = store.read(cx).state().clone();
        let defaults = compose_sidebar_for_state(&state).create_room_defaults;
        let parent = state.navigation.active_space_id.clone();
        let session = SESSIONS.fetch_add(1, Ordering::Relaxed);
        let command = open_command(session, defaults.visibility, parent.clone());
        dispatch(&store, cx, "open the access settings", |request_id| {
            CoreCommand::Room(RoomCommand::SetRoomAccessDraft {
                request_id,
                command,
            })
        });
        let name = crate::ui::text_input("dialog.roomNameOptional", window, cx);
        let topic = crate::ui::text_input("dialog.roomTopic", window, cx);
        let alias = crate::ui::text_input("dialog.roomAddress", window, cx);
        let mut subscriptions = vec![cx.observe_in(&store, window, |this, _, _, cx| {
            this.schedule_check(cx);
            cx.notify();
        })];
        for (input, kind) in [(&name, 0), (&topic, 1), (&alias, 2)] {
            subscriptions.push(cx.subscribe_in(
                input,
                window,
                move |this, input, event, window, cx| match event {
                    InputEvent::Change => {
                        if kind == 2 && !this.is_busy(this.store.read(cx).state()) {
                            let text = input.read(cx).value().to_string();
                            this.editing_address = true;
                            this.manual_alias = Some(text);
                            this.schedule_check(cx);
                        }
                        cx.notify();
                    }
                    InputEvent::PressEnter { .. }
                        if !input.update(cx, |input, _| input.is_composing()) =>
                    {
                        this.submit(window, cx)
                    }
                    _ => {}
                },
            ));
        }
        // However the dialog is closed, this session's draft and the address
        // check end with it.
        subscriptions.push(cx.on_release(|this, cx| {
            let scope = RoomAccessDraftScope::Create {
                session_id: this.session,
            };
            dispatch(&this.store, cx, "close the access settings", |request_id| {
                CoreCommand::Room(RoomCommand::SetRoomAccessDraft {
                    request_id,
                    command: RoomAccessDraftCommand::Reset { scope },
                })
            });
            if this.checked.is_some() {
                dispatch(&this.store, cx, "stop the address check", |request_id| {
                    CoreCommand::Room(RoomCommand::ClearRoomAddressAvailability { request_id })
                });
            }
        }));
        Self {
            store,
            dialog_id: None,
            session,
            parent,
            name,
            topic,
            alias,
            visibility: defaults.visibility,
            encrypted: defaults.encrypted,
            editing_address: false,
            manual_alias: None,
            checked: None,
            check_generation: 0,
            pending_create: None,
            address_conflict: None,
            focus_pending: true,
            _subscriptions: subscriptions,
        }
    }

    fn is_busy(&self, state: &AppState) -> bool {
        self.pending_create.is_some() || !state.basic_operation.is_idle()
    }

    fn clear_pending(&mut self, request_id: RequestId, cx: &mut Context<Self>) {
        if self.pending_create == Some(request_id) {
            self.pending_create = None;
            cx.notify();
        }
    }

    fn active_conflict(&self, address: &RoomAddressPreview) -> Option<&AddressConflict> {
        self.address_conflict
            .as_ref()
            .filter(|conflict| conflict.localpart == address.localpart)
    }

    fn handle_alias_in_use(
        &mut self,
        pending: PendingCreate,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.pending_create == Some(pending.request_id) {
            self.pending_create = None;
        }
        let localpart = pending.alias_localpart.unwrap_or_default();
        let full_address = pending
            .full_alias
            .unwrap_or_else(|| format!("#{localpart}:{}", pending.server));
        self.address_conflict = Some(AddressConflict {
            localpart: localpart.clone(),
            full_address,
            server: pending.server,
            room_name: pending.room_name,
        });
        self.editing_address = true;
        self.manual_alias = Some(localpart.clone());
        self.checked = Some(localpart.clone());
        self.check_generation += 1;
        self.alias.update(cx, |input, cx| {
            if input.value().as_ref() != localpart {
                input.set_value(localpart.clone(), window, cx);
            }
            input.focus(window, cx);
        });
        dispatch(&self.store, cx, "check the address", |request_id| {
            CoreCommand::Room(RoomCommand::CheckRoomAddressAvailability {
                request_id,
                alias_localpart: localpart,
            })
        });
        cx.notify();
    }

    fn dispatch_draft(&self, command: RoomAccessDraftCommand, cx: &mut App) {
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

    fn scope(&self) -> RoomAccessDraftScope {
        RoomAccessDraftScope::Create {
            session_id: self.session,
        }
    }

    fn address(&self, cx: &App) -> RoomAddressPreview {
        let store = self.store.read(cx);
        let mut preview = store
            .bridge()
            .preview_room_address(self.manual_alias.as_deref(), self.session);
        if preview.server_name.is_none()
            && preview.error == Some(RoomAddressError::NotReady)
            && let SessionState::Ready(session) = &store.state().session
            && let Some((_, server)) = session.user_id.split_once(':')
            && !server.is_empty()
        {
            preview.server_name = Some(server.to_owned());
            if preview.localpart.is_empty() {
                preview.error = Some(RoomAddressError::Empty);
            } else {
                preview.error = None;
                preview.full_alias = Some(format!("#{}:{server}", preview.localpart));
            }
        }
        preview
    }

    fn access(&self, cx: &App) -> CreateRoomAccessPreview {
        self.store.read(cx).bridge().preview_create_room_access(
            self.session,
            CreateRoomAccessPreviewInput {
                visibility: self.visibility,
                invited_only: false,
                encrypted: self.encrypted,
                parent_space_id: self.parent.clone(),
            },
        )
    }

    /// The rule shown as chosen: Core's draft once it has seeded one, else
    /// what the dialog opened with.
    fn rule(&self, state: &AppState, preview: &CreateRoomAccessPreview) -> RoomJoinRule {
        draft(state, self.session).and_then(|d| d.rule).unwrap_or(
            if self.visibility == CreateRoomVisibility::Public {
                RoomJoinRule::Public
            } else if preview.effective_rule == Some(RoomJoinRule::Restricted) {
                RoomJoinRule::Restricted
            } else {
                RoomJoinRule::Invite
            },
        )
    }

    /// Asks Core whether the shown address is free, after a pause in typing;
    /// stops the check when the address no longer needs one.
    fn schedule_check(&mut self, cx: &mut Context<Self>) {
        if self.pending_create.is_some() {
            return;
        }
        let target = (self.visibility == CreateRoomVisibility::Public)
            .then(|| self.address(cx))
            .filter(|a| a.error.is_none())
            .and_then(|a| a.full_alias.map(|_| a.localpart));
        if target == self.checked {
            return;
        }
        let previous = std::mem::replace(&mut self.checked, target.clone());
        self.check_generation += 1;
        let Some(localpart) = target else {
            if previous.is_some() {
                dispatch(&self.store, cx, "stop the address check", |request_id| {
                    CoreCommand::Room(RoomCommand::ClearRoomAddressAvailability { request_id })
                });
            }
            return;
        };
        let generation = self.check_generation;
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(CHECK_DELAY).await;
            this.update(cx, |this, cx| {
                if this.check_generation == generation && this.pending_create.is_none() {
                    dispatch(&this.store, cx, "check the address", |request_id| {
                        CoreCommand::Room(RoomCommand::CheckRoomAddressAvailability {
                            request_id,
                            alias_localpart: localpart,
                        })
                    });
                }
            })
            .ok();
        })
        .detach();
    }

    fn select_rule(&mut self, rule: RoomJoinRule, cx: &mut Context<Self>) {
        if self.is_busy(self.store.read(cx).state()) {
            return;
        }
        self.dispatch_draft(
            RoomAccessDraftCommand::Rule {
                scope: self.scope(),
                rule: Some(rule),
            },
            cx,
        );
        self.visibility = if rule == RoomJoinRule::Public {
            CreateRoomVisibility::Public
        } else {
            self.address_conflict = None;
            CreateRoomVisibility::Private
        };
        self.schedule_check(cx);
        cx.notify();
    }

    fn set_history(&mut self, history: RoomHistoryVisibility, cx: &mut Context<Self>) {
        if self.is_busy(self.store.read(cx).state()) {
            return;
        }
        self.dispatch_draft(
            RoomAccessDraftCommand::History {
                scope: self.scope(),
                history: Some(history),
            },
            cx,
        );
    }

    fn can_submit(
        &self,
        address: &RoomAddressPreview,
        access: &CreateRoomAccessPreview,
        cx: &App,
    ) -> bool {
        let state = self.store.read(cx).state();
        if self.is_busy(state) {
            return false;
        }
        let access_ok = access.rejection.is_none();
        let address_ok = self.visibility != CreateRoomVisibility::Public
            || (address.error.is_none()
                && address.full_alias.is_some()
                && self.active_conflict(address).is_none()
                && matches!(
                    &state.room_address_availability,
                    RoomAddressAvailabilityState::Checked { full_alias, availability, .. }
                        if Some(full_alias) == address.full_alias.as_ref()
                            && *availability != RoomAddressAvailability::InUse
                ));
        access_ok && address_ok
    }

    fn submit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let address = self.address(cx);
        let access = self.access(cx);
        if !self.can_submit(&address, &access, cx) {
            return;
        }
        let state = self.store.read(cx).state().clone();
        let public = self.visibility == CreateRoomVisibility::Public;
        let room_name = self.name.read(cx).value().trim().to_owned();
        let topic = self.topic.read(cx).value().trim().to_owned();
        let d = draft(&state, self.session);
        // An untouched draft keeps Core's legacy preset path.
        let rule = d.filter(|d| d.touched).and_then(|d| d.rule);
        let alias_localpart = public.then(|| address.localpart.trim().to_owned());
        let parent = self.parent.clone().map(|space_id| {
            let space_name = state
                .spaces
                .iter()
                .find(|s| s.space_id == space_id)
                .map(|s| s.display_name.clone())
                .filter(|name| !name.trim().is_empty())
                .unwrap_or_else(|| space_id.clone());
            (space_id, space_name)
        });
        let options = CreateRoomOptions {
            name: room_name.clone(),
            topic: (!topic.is_empty()).then_some(topic),
            alias_localpart: alias_localpart.clone(),
            encrypted: !public && self.encrypted,
            invited_only: false,
            visibility: self.visibility,
            parent_space: self
                .parent
                .clone()
                .map(|space_id| CreateRoomParentSpace { space_id }),
            access_policy: rule.map(|rule| RoomAccessPolicy {
                rule,
                allow_targets: if matches!(
                    rule,
                    RoomJoinRule::Restricted | RoomJoinRule::KnockRestricted
                ) {
                    d.map(|d| d.allow_targets.clone()).unwrap_or_default()
                } else {
                    Vec::new()
                },
            }),
            history: d.and_then(|d| d.history),
        };
        let request_id = self.store.read(cx).bridge().send(|request_id| {
            CoreCommand::Room(RoomCommand::CreateRoom {
                request_id,
                options,
            })
        });
        self.pending_create = Some(request_id);
        PendingCreateTracker::start(
            self.store.clone(),
            PendingCreate {
                request_id,
                room_name,
                parent,
                alias_localpart,
                full_alias: address.full_alias.clone(),
                server: address.server_name.clone().unwrap_or_default(),
                created_room_id: None,
                saw_creating: false,
                lagged: false,
            },
            cx.weak_entity(),
            self.dialog_id,
            window,
            cx,
        );
        cx.notify();
    }

    fn address_section(
        &mut self,
        address: &RoomAddressPreview,
        state: &AppState,
        busy: bool,
        cx: &mut Context<Self>,
    ) -> Div {
        let muted = cx.theme().muted_foreground;
        let in_use = matches!(
            &state.room_address_availability,
            RoomAddressAvailabilityState::Checked { full_alias, availability: RoomAddressAvailability::InUse, .. }
                if Some(full_alias) == address.full_alias.as_ref()
        );
        let active_conflict = self.active_conflict(address).cloned();
        let editing = self.editing_address
            || in_use
            || active_conflict.is_some()
            || matches!(
                address.error,
                Some(RoomAddressError::Invalid | RoomAddressError::Empty)
            );
        let server = address.server_name.clone().unwrap_or_default();
        let shown = address
            .full_alias
            .clone()
            .map(SharedString::from)
            .unwrap_or_else(|| t("dialog.roomAddressPending"));
        let availability = match &state.room_address_availability {
            RoomAddressAvailabilityState::Idle => None,
            RoomAddressAvailabilityState::Checking { full_alias, .. }
                if Some(full_alias) == address.full_alias.as_ref() =>
            {
                Some((
                    Some(tf("dialog.roomAddressChecking", &[("address", full_alias)])),
                    None,
                ))
            }
            RoomAddressAvailabilityState::Checked {
                full_alias,
                availability,
                suggestion,
                ..
            } if Some(full_alias) == address.full_alias.as_ref() => Some((
                match availability {
                    RoomAddressAvailability::Available => Some(tf(
                        "dialog.roomAddressAvailable",
                        &[("address", full_alias)],
                    )),
                    RoomAddressAvailability::InUse if active_conflict.is_some() => None,
                    RoomAddressAvailability::InUse => Some(tf(
                        "dialog.roomAddressTaken",
                        &[("address", full_alias), ("server", &server)],
                    )),
                    RoomAddressAvailability::Unknown => Some(t("dialog.roomAddressCheckUnknown")),
                },
                suggestion.clone(),
            )),
            _ => None,
        };
        v_flex()
            .gap_1()
            .child(
                div()
                    .text_sm()
                    .font_weight(FontWeight::MEDIUM)
                    .child(t("dialog.roomAddress")),
            )
            .child(ui::muted(t("dialog.roomAddressNameVsAddress"), cx))
            .child(if editing {
                v_flex()
                    .gap_1()
                    .child(
                        h_flex()
                            .gap_1()
                            .items_center()
                            .child("#")
                            .child(
                                div()
                                    .id("create-address-input")
                                    .test_support()
                                    .flex_1()
                                    .min_w_0()
                                    .child(Input::new(&self.alias).disabled(busy)),
                            )
                            .when(!server.is_empty(), |this| {
                                this.child(
                                    div()
                                        .flex_none()
                                        .text_color(muted)
                                        .child(format!(":{server}")),
                                )
                            }),
                    )
                    .child(
                        v_flex()
                            .gap_0p5()
                            .child(ui::muted(
                                if server.is_empty() {
                                    t("dialog.roomAddressHelp")
                                } else {
                                    SharedString::from(format!(
                                        "{} {}",
                                        t("dialog.roomAddressHelp"),
                                        tf("dialog.roomAddressScope", &[("server", &server)])
                                    ))
                                },
                                cx,
                            ))
                            .child({
                                let about = t("dialog.roomAddressAbout");
                                div().flex().child(
                                    Button::new("create-address-about")
                                        .link()
                                        .xsmall()
                                        .label(about.clone())
                                        .on_click(|_, _, cx| cx.open_url(ROOM_ADDRESS_ABOUT_URL))
                                        .test_text(about),
                                )
                            }),
                    )
                    .child(ui::muted(
                        match (&address.full_alias, address.error) {
                            (Some(alias), _) => {
                                tf("dialog.roomAddressPreview", &[("address", alias)])
                            }
                            (None, Some(RoomAddressError::Empty)) => t("dialog.roomAddressEmpty"),
                            (None, Some(RoomAddressError::Invalid)) => {
                                t("dialog.roomAddressInvalid")
                            }
                            _ => t("dialog.roomAddressPending"),
                        },
                        cx,
                    ))
                    .into_any_element()
            } else {
                h_flex()
                    .gap_2()
                    .items_center()
                    .child(
                        div()
                            .id("create-address")
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_sm()
                            .child(shown),
                    )
                    .child(
                        Button::new("create-address-change")
                            .label(t("dialog.roomAddressChange"))
                            .tooltip(t("dialog.roomAddressChangeLabel"))
                            .disabled(busy)
                            .on_click(cx.listener(|this, _, window, cx| {
                                if this.is_busy(this.store.read(cx).state()) {
                                    return;
                                }
                                let text = this.address(cx).localpart;
                                this.alias.update(cx, |input, cx| {
                                    input.set_value(text, window, cx);
                                    input.focus(window, cx);
                                });
                                this.editing_address = true;
                                cx.notify();
                            })),
                    )
                    .into_any_element()
            })
            .when_some(active_conflict, |this, conflict| {
                let text = address_conflict_text(&conflict);
                this.child(ui::problem(text.clone(), cx).test_text(text))
            })
            .when_some(availability, |this, (message, suggestion)| {
                this.when_some(message, |this, message| this.child(ui::muted(message, cx)))
                    .when_some(suggestion, |this, suggestion| {
                        let localpart = suggestion.localpart.clone();
                        this.child(
                            h_flex()
                                .gap_2()
                                .items_center()
                                .child(div().flex_1().min_w_0().child(ui::muted(
                                    tf(
                                        "dialog.roomAddressSuggestion",
                                        &[("address", &suggestion.full_alias)],
                                    ),
                                    cx,
                                )))
                                .child(
                                    Button::new("create-address-suggestion")
                                        .label(t("dialog.roomAddressUseSuggestion"))
                                        .disabled(busy)
                                        .on_click(cx.listener(move |this, _, window, cx| {
                                            if this.is_busy(this.store.read(cx).state()) {
                                                return;
                                            }
                                            let text = localpart.clone();
                                            this.alias.update(cx, |input, cx| {
                                                input.set_value(text, window, cx)
                                            });
                                        })),
                                ),
                        )
                    })
            })
    }
}

fn space_link_outcome(
    store: &Entity<Store>,
    space_id: &str,
    room_id: &str,
    cx: &App,
) -> Option<SpaceChildLinkOutcome> {
    let store = store.read(cx);
    store
        .state()
        .space_child_links
        .latest(space_id, room_id)
        .map(|entry| entry.outcome)
        .or_else(|| {
            store
                .bridge()
                .snapshot()
                .space_child_links
                .latest(space_id, room_id)
                .map(|entry| entry.outcome)
        })
}

fn space_link_outcome_by_request(
    store: &Entity<Store>,
    space_id: &str,
    request_id: u64,
    cx: &App,
) -> Option<SpaceChildLinkOutcome> {
    let find = |state: &AppState| {
        state
            .space_child_links
            .entries
            .iter()
            .rev()
            .find(|entry| entry.request_id == request_id && entry.space_id == space_id)
            .map(|entry| entry.outcome)
    };
    let store = store.read(cx);
    find(store.state()).or_else(|| find(&store.bridge().snapshot()))
}

fn draft(state: &AppState, session: u64) -> Option<&koushi_gpui_bridge::state::RoomAccessDraft> {
    state.room_management.draft.as_ref().filter(|d| {
        d.scope
            == RoomAccessDraftScope::Create {
                session_id: session,
            }
    })
}

impl Render for CreateRoomDialog {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if std::mem::take(&mut self.focus_pending) {
            self.name.update(cx, |input, cx| input.focus(window, cx));
        }
        let state = self.store.read(cx).state().clone();
        let access = self.access(cx);
        let address = self.address(cx);
        let rule = self.rule(&state, &access);
        let space_name = self.parent.as_ref().and_then(|id| {
            state
                .spaces
                .iter()
                .find(|s| &s.space_id == id)
                .map(|s| s.display_name.clone())
        });
        let options = choices(space_name.as_deref(), Some(&access));
        let selected = options.iter().position(|c| c.rule == rule);
        let hint = selected.and_then(|i| options[i].hint.clone());
        let labels: Vec<SharedString> = options.iter().map(|c| c.label.clone()).collect();
        let rules: Vec<RoomJoinRule> = options.iter().map(|c| c.rule).collect();
        let public = rule == RoomJoinRule::Public;
        let history = draft(&state, self.session)
            .and_then(|d| d.history)
            .unwrap_or(access.effective_history);
        let earlier_invited = matches!(
            history,
            RoomHistoryVisibility::Invited | RoomHistoryVisibility::Joined
        );
        let joined_spaces: Vec<(String, String)> = state
            .spaces
            .iter()
            .map(|s| (s.space_id.clone(), s.display_name.clone()))
            .collect();
        let picked = draft(&state, self.session)
            .map(|d| d.selected_allow_targets.clone())
            .unwrap_or_default();
        let targets = matches!(
            rule,
            RoomJoinRule::Restricted | RoomJoinRule::KnockRestricted
        ) && joined_spaces.len() > 1;
        let busy = self.is_busy(&state);
        let ready = self.can_submit(&address, &access, cx);
        let summary = [
            &access.outcome.join,
            &access.outcome.history,
            &access.outcome.encryption,
        ]
        .into_iter()
        .map(line)
        .collect::<Vec<_>>()
        .join(" · ");
        let room = (window.viewport_size().height - rems(8.).to_pixels(window.rem_size()))
            .max(rems(10.).to_pixels(window.rem_size()));
        let address_section = public.then(|| self.address_section(&address, &state, busy, cx));
        v_flex()
            .w_full()
            .min_w_0()
            .gap_3()
            .child(
                v_flex()
                    .w_full()
                    .min_w_0()
                    .max_h(room - rems(5.).to_pixels(window.rem_size()))
                    .overflow_y_scrollbar()
                    .id("create-room-body")
                    .gap_3()
                    .child(Input::new(&self.name).disabled(busy))
                    .child(ui::muted(t("dialog.roomNameOptionalHelp"), cx))
                    .child(
                        v_flex()
                            .gap_1()
                            .child(
                                div()
                                    .text_sm()
                                    .font_weight(FontWeight::MEDIUM)
                                    .child(t("dialog.createWhoCanJoin")),
                            )
                            .child(
                                RadioGroup::new("create-access")
                                    .children(labels)
                                    .when_some(selected, |this, i| this.selected_index(Some(i)))
                                    .disabled(busy)
                                    .on_change(cx.listener(move |this, index: &usize, _, cx| {
                                        if let Some(rule) = rules.get(*index) {
                                            this.select_rule(*rule, cx)
                                        }
                                    })),
                            )
                            .when_some(hint, |this, hint| this.child(ui::muted(hint, cx)))
                            .when(targets, |this| {
                                this.child(ui::muted(t("room.accessAllowTargets"), cx))
                                    .children(joined_spaces.iter().map(|(id, name)| {
                                        let (target, on) = (id.clone(), picked.contains(id));
                                        Checkbox::new(SharedString::from(format!("allow-{id}")))
                                            .label(name.clone())
                                            .checked(on)
                                            .disabled(busy)
                                            .on_click(cx.listener(
                                                move |this, checked: &bool, _, cx| {
                                                    if this.is_busy(this.store.read(cx).state()) {
                                                        return;
                                                    }
                                                    this.dispatch_draft(
                                                        RoomAccessDraftCommand::ToggleAllowTarget {
                                                            scope: this.scope(),
                                                            target: target.clone(),
                                                            selected: *checked,
                                                        },
                                                        cx,
                                                    );
                                                },
                                            ))
                                    }))
                            })
                            .when(!public, |this| {
                                this.child(
                                    Checkbox::new("room-encrypted")
                                        .label(t("dialog.encryptedRoom"))
                                        .checked(self.encrypted)
                                        .disabled(busy)
                                        .on_click(cx.listener(|this, checked: &bool, _, cx| {
                                            if this.is_busy(this.store.read(cx).state()) {
                                                return;
                                            }
                                            this.encrypted = *checked;
                                            cx.notify();
                                        })),
                                )
                            })
                            .when(access.room_version_pinned, |this| {
                                this.child(ui::muted(t("room.accessRoomVersionPinned"), cx))
                            }),
                    )
                    .child(
                        v_flex()
                            .gap_1()
                            .child(
                                div()
                                    .text_sm()
                                    .font_weight(FontWeight::MEDIUM)
                                    .child(t("dialog.createEarlierMessages")),
                            )
                            .child(
                                RadioGroup::new("create-history")
                                    .children([
                                        t("dialog.createHistoryShared"),
                                        t("dialog.createHistoryInvited"),
                                    ])
                                    .selected_index(Some(usize::from(earlier_invited)))
                                    .disabled(busy)
                                    .on_change(cx.listener(|this, index: &usize, _, cx| {
                                        this.set_history(
                                            if *index == 0 {
                                                RoomHistoryVisibility::Shared
                                            } else {
                                                RoomHistoryVisibility::Invited
                                            },
                                            cx,
                                        )
                                    })),
                            )
                            .when(public, |this| {
                                this.child(
                                    Checkbox::new("room-world-readable")
                                        .label(t("dialog.createHistoryWorldReadable"))
                                        .checked(history == RoomHistoryVisibility::WorldReadable)
                                        .disabled(busy)
                                        .on_click(cx.listener(|this, checked: &bool, _, cx| {
                                            this.set_history(
                                                if *checked {
                                                    RoomHistoryVisibility::WorldReadable
                                                } else {
                                                    RoomHistoryVisibility::Shared
                                                },
                                                cx,
                                            )
                                        })),
                                )
                            }),
                    )
                    .child(Input::new(&self.topic).disabled(busy))
                    .when_some(address_section, |this, section| this.child(section)),
            )
            .when_some(access.rejection, |this, rejection| {
                this.child(ui::problem(rejection_text(rejection), cx))
            })
            .child(
                div()
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .child(summary),
            )
            .child(
                h_flex()
                    .justify_end()
                    .gap_2()
                    .child(
                        Button::new("cancel")
                            .label(t("action.cancel"))
                            .tooltip(t("dialog.cancelCreate"))
                            .on_click(|_, window, cx| crate::ui::close_dialog(window, cx)),
                    )
                    .child(
                        Button::new("create")
                            .primary()
                            .label(t("action.create"))
                            .disabled(!ready)
                            .on_click(cx.listener(|this, _, window, cx| this.submit(window, cx))),
                    ),
            )
    }
}

struct CreateSpaceDialog {
    store: Entity<Store>,
    name: Entity<InputState>,
    focus_pending: bool,
    _subscriptions: Vec<Subscription>,
}

impl CreateSpaceDialog {
    fn new(store: Entity<Store>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let name = crate::ui::text_input("dialog.spaceName", window, cx);
        let typing = cx.subscribe_in(
            &name,
            window,
            |this, input, event, window, cx| match event {
                InputEvent::Change => cx.notify(),
                InputEvent::PressEnter { .. }
                    if !input.update(cx, |input, _| input.is_composing()) =>
                {
                    this.submit(window, cx)
                }
                _ => {}
            },
        );
        Self {
            store,
            name,
            focus_pending: true,
            _subscriptions: vec![typing],
        }
    }

    fn text(&self, cx: &App) -> String {
        self.name.read(cx).value().trim().to_owned()
    }

    fn submit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let name = self.text(cx);
        if name.is_empty() {
            return;
        }
        dispatch(&self.store, cx, "create the space", |request_id| {
            CoreCommand::Room(RoomCommand::CreateSpace { request_id, name })
        });
        crate::ui::close_dialog(window, cx);
    }
}

impl Render for CreateSpaceDialog {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if std::mem::take(&mut self.focus_pending) {
            self.name.update(cx, |input, cx| input.focus(window, cx));
        }
        let ready = !self.text(cx).is_empty();
        v_flex()
            .w_full()
            .min_w_0()
            .gap_4()
            .child(Input::new(&self.name))
            .child(
                h_flex()
                    .justify_end()
                    .gap_2()
                    .child(
                        Button::new("cancel")
                            .label(t("action.cancel"))
                            .tooltip(t("dialog.cancelCreate"))
                            .on_click(|_, window, cx| crate::ui::close_dialog(window, cx)),
                    )
                    .child(
                        Button::new("create-space")
                            .primary()
                            .label(t("action.create"))
                            .disabled(!ready)
                            .on_click(cx.listener(|this, _, window, cx| this.submit(window, cx))),
                    ),
            )
    }
}
