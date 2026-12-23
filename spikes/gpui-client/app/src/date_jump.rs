//! Asks for a date and time and shows the room's message nearest to it. Core
//! finds the message.

use gpui_kit::{
    component::{
        ActiveTheme as _, Disableable as _, WindowExt as _,
        button::{Button, ButtonVariants as _},
        date_picker::{DatePicker, DatePickerState},
        h_flex, v_flex,
    },
    *,
};
use koushi_gpui_bridge::protocol::{AppCommand, CoreCommand};

use crate::{i18n::t, store::Store};

pub struct DateJump {
    store: Entity<Store>,
    room_id: String,
    picker: Entity<DatePickerState>,
    _subscription: Subscription,
}

impl DateJump {
    pub fn new(
        store: Entity<Store>,
        room_id: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let now = jiff::ZonedDateTime::now().datetime();
        let picker = cx.new(|cx| {
            let mut picker = DatePickerState::new(window, cx)
                .date_format("%Y-%m-%d %H:%M")
                .time_precision(Default::default());
            picker.set_date_time(now, window, cx);
            picker
        });
        Self {
            _subscription: cx.observe(&picker, |_, _, cx| cx.notify()),
            store,
            room_id,
            picker,
        }
    }

    pub fn picker(&self) -> &Entity<DatePickerState> {
        &self.picker
    }

    /// The chosen time on this computer's clock. `None` while none is chosen.
    pub fn timestamp_ms(&self, cx: &App) -> Option<u64> {
        let chosen = self.picker.read(cx).date_time().start()?;
        let at = chosen
            .to_zoned_datetime(jiff::tz::TimeZone::system())
            .ok()?;
        u64::try_from(at.timestamp().as_millisecond()).ok()
    }

    fn go(&self, window: &mut Window, cx: &mut App) {
        let Some(timestamp_ms) = self.timestamp_ms(cx) else {
            return;
        };
        let room_id = self.room_id.clone();
        self.store.update(cx, |store, _| {
            let request = store.bridge().send(|request_id| {
                CoreCommand::App(AppCommand::OpenTimelineAtTimestamp {
                    request_id,
                    room_id,
                    timestamp_ms,
                })
            });
            store.watch(request, t("timeline.jumpToDate"));
        });
        crate::ui::close_dialog(window, cx);
    }
}

impl Render for DateJump {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let ready = self.timestamp_ms(cx).is_some();
        v_flex()
            .gap_3()
            .child(
                div()
                    .text_sm()
                    .text_color(cx.theme().muted_foreground)
                    .child(t("timeline.jumpToDateCopy")),
            )
            .child(DatePicker::new(&self.picker).accessibility_label(t("timeline.jumpToDate")))
            .child(
                h_flex().justify_end().child(
                    Button::new("date-jump-go")
                        .primary()
                        .label(t("timeline.jumpToDateGo"))
                        .disabled(!ready)
                        .on_click(cx.listener(|this, _, window, cx| this.go(window, cx))),
                ),
            )
    }
}

pub fn open(store: Entity<Store>, room_id: String, window: &mut Window, cx: &mut App) {
    let view = cx.new(|cx| DateJump::new(store, room_id, window, cx));
    window.open_dialog(cx, move |dialog, _, _| {
        dialog
            .w(px(380.))
            .title(t("timeline.jumpToDate"))
            .child(view.clone())
    });
}
