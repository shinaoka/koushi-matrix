//! Reporting a room to the homeserver's administrators.

use gpui_kit::{
    component::{
        ActiveTheme as _, Disableable as _, WindowExt as _,
        button::{Button, ButtonVariants as _},
        h_flex,
        input::{Input, InputEvent, InputState},
        v_flex,
    },
    *,
};
use koushi_gpui_bridge::protocol::{CoreCommand, RoomCommand};

use crate::{i18n::t, sidebar::dispatch, store::Store};

/// Asks why, then reports the room to the homeserver's administrators.
pub fn report_room(store: Entity<Store>, room_id: String, window: &mut Window, cx: &mut App) {
    let view = cx.new(|cx| ReportDialog::new(store, room_id, window, cx));
    window.open_dialog(cx, move |dialog, _, _| {
        dialog
            .title(t("dialog.reportReasonTitle"))
            .w(px(440.))
            .on_ok(|_, _, _| false)
            .child(view.clone())
    });
}

/// The reason must not be empty: nothing is sent without one.
pub fn can_report(reason: &str) -> bool {
    !reason.trim().is_empty()
}

pub struct ReportDialog {
    store: Entity<Store>,
    room_id: String,
    reason: Entity<InputState>,
    focus_pending: bool,
    _subscriptions: Vec<Subscription>,
}

impl ReportDialog {
    pub fn new(
        store: Entity<Store>,
        room_id: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let reason = cx
            .new(|cx| InputState::new(window, cx).placeholder(t("dialog.reportReasonPlaceholder")));
        let typing = cx.subscribe_in(
            &reason,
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
            room_id,
            reason,
            focus_pending: true,
            _subscriptions: vec![typing],
        }
    }

    fn reason(&self, cx: &App) -> String {
        self.reason.read(cx).value().trim().to_owned()
    }

    pub fn submit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let reason = self.reason(cx);
        if !can_report(&reason) {
            return;
        }
        let room_id = self.room_id.clone();
        dispatch(&self.store, cx, "report the room", |request_id| {
            CoreCommand::Room(RoomCommand::ReportRoom {
                request_id,
                room_id,
                reason,
            })
        });
        window.close_dialog(cx);
    }
}

impl Render for ReportDialog {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if std::mem::take(&mut self.focus_pending) {
            self.reason.update(cx, |input, cx| input.focus(window, cx));
        }
        let ready = can_report(&self.reason(cx));
        v_flex()
            .w_full()
            .min_w_0()
            .gap_4()
            .child(
                v_flex()
                    .gap_1()
                    .child(
                        div()
                            .text_sm()
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(cx.theme().foreground)
                            .child(t("dialog.reportReasonLabel")),
                    )
                    .child(Input::new(&self.reason)),
            )
            .child(
                h_flex()
                    .justify_end()
                    .gap_2()
                    .child(
                        Button::new("report-cancel")
                            .label(t("action.cancel"))
                            .on_click(|_, window, cx| window.close_dialog(cx)),
                    )
                    .child(
                        Button::new("report-send")
                            .primary()
                            .label(t("action.report"))
                            .disabled(!ready)
                            .on_click(cx.listener(|this, _, window, cx| this.submit(window, cx))),
                    ),
            )
    }
}
