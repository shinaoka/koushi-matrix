//! Create a room, start a direct message, join a room, and the room details.

use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    component::{
        ActiveTheme as _, WindowExt as _,
        button::{Button, ButtonVariants as _},
        h_flex,
        input::{Input, InputEvent, InputState},
        switch::Switch,
        v_flex,
    },
    *,
};
use koushi_gpui_bridge::{
    protocol::{
        CoreCommand, CreateRoomOptions, CreateRoomParentSpace, DirectMessageMissingPolicy,
        RoomCommand,
    },
    state::compose_sidebar_for_state,
};

use crate::{i18n::t, sidebar::dispatch, store::Store};

fn valid_user_id(text: &str) -> bool {
    text.strip_prefix('@')
        .and_then(|rest| rest.split_once(':'))
        .is_some_and(|(local, server)| {
            !local.is_empty() && !server.is_empty() && !text.contains(char::is_whitespace)
        })
}

/// `!id:server` or `#alias:server`.
fn room_target_server(text: &str) -> Option<&str> {
    let rest = text.strip_prefix(['!', '#'])?;
    let (local, server) = rest.split_once(':')?;
    (!local.is_empty() && !server.is_empty() && !text.contains(char::is_whitespace))
        .then_some(server)
}

fn input<V: 'static>(
    placeholder: impl Into<SharedString>,
    window: &mut Window,
    cx: &mut Context<V>,
) -> Entity<InputState> {
    cx.new(|cx| InputState::new(window, cx).placeholder(placeholder.into()))
}

fn field(
    label: impl Into<SharedString>,
    input: &Entity<InputState>,
    error: Option<&SharedString>,
    cx: &App,
) -> impl IntoElement {
    v_flex()
        .gap_1()
        .child(
            div()
                .text_sm()
                .font_weight(FontWeight::MEDIUM)
                .child(label.into()),
        )
        .child(Input::new(input))
        .when_some(error.cloned(), |this, error| {
            this.child(div().text_xs().text_color(cx.theme().danger).child(error))
        })
}

fn open_dialog<V: Render + 'static>(
    title: SharedString,
    view: Entity<V>,
    window: &mut Window,
    cx: &mut App,
) {
    window.open_dialog(cx, move |dialog, _, _| {
        dialog
            .title(title.clone())
            .w(px(440.))
            .on_ok(|_, _, _| false)
            .child(view.clone())
    });
}

pub fn open_create_room(store: Entity<Store>, window: &mut Window, cx: &mut App) {
    let view = cx.new(|cx| CreateRoomDialog::new(store, window, cx));
    open_dialog(t("dialog.createRoomTitle"), view, window, cx);
}

pub fn open_start_dm(store: Entity<Store>, window: &mut Window, cx: &mut App) {
    let view = cx.new(|cx| TargetDialog::new(store, TargetKind::DirectMessage, window, cx));
    open_dialog(t("dialog.newDmTitle"), view, window, cx);
}

pub fn open_join_room(store: Entity<Store>, window: &mut Window, cx: &mut App) {
    let view = cx.new(|cx| TargetDialog::new(store, TargetKind::JoinRoom, window, cx));
    open_dialog(t("directory.join"), view, window, cx);
}

pub struct CreateRoomDialog {
    store: Entity<Store>,
    name: Entity<InputState>,
    encrypted: bool,
    error: Option<SharedString>,
    focus_pending: bool,
    _subscriptions: Vec<Subscription>,
}

impl CreateRoomDialog {
    pub fn new(store: Entity<Store>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let encrypted = compose_sidebar_for_state(store.read(cx).state())
            .create_room_defaults
            .encrypted;
        let name = input(t("dialog.roomName"), window, cx);
        let typing = cx.subscribe_in(
            &name,
            window,
            |this, input, event, window, cx| match event {
                InputEvent::Change => {
                    this.error = None;
                    cx.notify();
                }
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
            encrypted,
            error: None,
            focus_pending: true,
            _subscriptions: vec![typing],
        }
    }

    fn submit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let name = self.name.read(cx).value().trim().to_owned();
        if name.is_empty() {
            self.error = Some("Enter a name for the room".into());
            cx.notify();
            return;
        }
        let state = self.store.read(cx).state().clone();
        let defaults = compose_sidebar_for_state(&state).create_room_defaults;
        let options = CreateRoomOptions {
            name,
            topic: None,
            alias_localpart: None,
            encrypted: self.encrypted,
            invited_only: defaults.invited_only,
            visibility: defaults.visibility,
            parent_space: state
                .navigation
                .active_space_id
                .clone()
                .map(|space_id| CreateRoomParentSpace { space_id }),
            access_policy: None,
            history: None,
        };
        dispatch(&self.store, cx, "create the room", |request_id| {
            CoreCommand::Room(RoomCommand::CreateRoom {
                request_id,
                options,
            })
        });
        window.close_dialog(cx);
    }
}

impl Render for CreateRoomDialog {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if std::mem::take(&mut self.focus_pending) {
            self.name.update(cx, |input, cx| input.focus(window, cx));
        }
        v_flex()
            .w_full()
            .min_w_0()
            .gap_4()
            .child(field(
                t("dialog.roomName"),
                &self.name,
                self.error.as_ref(),
                cx,
            ))
            .child(
                Switch::new("room-encrypted")
                    .label(t("dialog.encryptedRoom"))
                    .checked(self.encrypted)
                    .on_change(cx.listener(|this, value: &bool, _, cx| {
                        this.encrypted = *value;
                        cx.notify();
                    })),
            )
            .child(
                h_flex()
                    .justify_end()
                    .gap_2()
                    .child(
                        Button::new("cancel")
                            .label(t("action.cancel"))
                            .on_click(|_, window, cx| window.close_dialog(cx)),
                    )
                    .child(
                        Button::new("create")
                            .primary()
                            .label(t("action.create"))
                            .on_click(cx.listener(|this, _, window, cx| this.submit(window, cx))),
                    ),
            )
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum TargetKind {
    DirectMessage,
    JoinRoom,
}

/// One field naming a user or a room.
struct TargetDialog {
    store: Entity<Store>,
    kind: TargetKind,
    target: Entity<InputState>,
    error: Option<SharedString>,
    focus_pending: bool,
    _subscriptions: Vec<Subscription>,
}

impl TargetDialog {
    fn new(
        store: Entity<Store>,
        kind: TargetKind,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let target = input(
            match kind {
                TargetKind::DirectMessage => "@user:example.org",
                TargetKind::JoinRoom => "#room:example.org or !id:example.org",
            },
            window,
            cx,
        );
        let typing = cx.subscribe_in(
            &target,
            window,
            |this, input, event, window, cx| match event {
                InputEvent::Change => {
                    this.error = None;
                    cx.notify();
                }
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
            kind,
            target,
            error: None,
            focus_pending: true,
            _subscriptions: vec![typing],
        }
    }

    fn submit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let text = self.target.read(cx).value().trim().to_owned();
        match self.kind {
            TargetKind::DirectMessage => {
                if !valid_user_id(&text) {
                    self.error = Some("Enter a user ID such as @name:example.org".into());
                    cx.notify();
                    return;
                }
                dispatch(&self.store, cx, "start the conversation", |request_id| {
                    CoreCommand::Room(RoomCommand::StartDirectMessage {
                        request_id,
                        user_id: text,
                        missing: DirectMessageMissingPolicy::Create,
                    })
                });
            }
            TargetKind::JoinRoom => {
                let Some(server) = room_target_server(&text).map(str::to_owned) else {
                    self.error =
                        Some("Enter a room address such as #room:example.org or a room ID".into());
                    cx.notify();
                    return;
                };
                dispatch(&self.store, cx, "join the room", |request_id| {
                    CoreCommand::Room(RoomCommand::JoinDirectoryRoom {
                        request_id,
                        room_id_or_alias: text,
                        via_servers: vec![server],
                    })
                });
            }
        }
        window.close_dialog(cx);
    }
}

impl Render for TargetDialog {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if std::mem::take(&mut self.focus_pending) {
            self.target.update(cx, |input, cx| input.focus(window, cx));
        }
        let (label, action) = match self.kind {
            TargetKind::DirectMessage => (t("dialog.matrixUserId"), t("dialog.startDm")),
            TargetKind::JoinRoom => (t("dialog.roomAddress"), t("directory.join")),
        };
        v_flex()
            .w_full()
            .min_w_0()
            .gap_4()
            .child(field(label, &self.target, self.error.as_ref(), cx))
            .child(
                h_flex()
                    .justify_end()
                    .gap_2()
                    .child(
                        Button::new("cancel")
                            .label(t("action.cancel"))
                            .on_click(|_, window, cx| window.close_dialog(cx)),
                    )
                    .child(
                        Button::new("confirm")
                            .primary()
                            .label(action)
                            .on_click(cx.listener(|this, _, window, cx| this.submit(window, cx))),
                    ),
            )
    }
}

/// Details of one room, shown in the right column.
pub struct RoomInfo;

impl RoomInfo {
    pub fn open(_store: Entity<Store>, room_id: String, _window: &mut Window, cx: &mut App) {
        crate::panels::open(crate::panels::Panel::RoomInfo { room_id }, cx);
    }
}
