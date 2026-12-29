//! Start a direct message, and the room details; creating a room or a space
//! is in `create`.

mod create;

use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    component::{
        ActiveTheme as _, WindowExt as _,
        button::{Button, ButtonVariants as _},
        h_flex,
        input::{Input, InputEvent, InputState},
        v_flex,
    },
    *,
};
use koushi_gpui_bridge::protocol::{CoreCommand, DirectMessageMissingPolicy, RoomCommand};

use crate::{i18n::t, sidebar::dispatch, store::Store};

fn valid_user_id(text: &str) -> bool {
    text.strip_prefix('@')
        .and_then(|rest| rest.split_once(':'))
        .is_some_and(|(local, server)| {
            !local.is_empty() && !server.is_empty() && !text.contains(char::is_whitespace)
        })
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

pub fn open_start_dm(store: Entity<Store>, window: &mut Window, cx: &mut App) {
    let view = cx.new(|cx| TargetDialog::new(store, TargetKind::DirectMessage, window, cx));
    open_dialog(t("dialog.newDmTitle"), view, window, cx);
}

pub use create::{
    AddressConflict, CreateRoomDialog, address_conflict_text, created_link_failed_text,
    open_create_room, open_create_space, open_created_link_failed,
};

#[derive(Clone, Copy, PartialEq, Eq)]
enum TargetKind {
    DirectMessage,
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
                TargetKind::DirectMessage => t("dialog.matrixUserId"),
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
                    self.error = Some(t("dialog.inviteInvalidMatrixId"));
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
        }
        crate::ui::close_dialog(window, cx);
    }
}

impl Render for TargetDialog {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if std::mem::take(&mut self.focus_pending) {
            self.target.update(cx, |input, cx| input.focus(window, cx));
        }
        let (label, action) = match self.kind {
            TargetKind::DirectMessage => (t("dialog.matrixUserId"), t("dialog.startDm")),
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
                            .on_click(|_, window, cx| crate::ui::close_dialog(window, cx)),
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
