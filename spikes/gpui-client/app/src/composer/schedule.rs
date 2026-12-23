//! Scheduled send: choosing a time, and listing, rescheduling and cancelling
//! this room's scheduled messages. Core keeps the reservations
//! (`state.scheduled_sends`) and says how they are delivered: by the server
//! (delayed events) or by a local fallback that only works while the app runs.

use std::rc::Rc;

use gpui_kit::{
    component::{
        ActiveTheme as _, Disableable as _, IconName, Sizable as _, WindowExt as _,
        button::{Button, ButtonVariants as _},
        h_flex,
        input::{Input, InputEvent, InputState},
        v_flex,
    },
    prelude::FluentBuilder as _,
    *,
};
use koushi_gpui_bridge::{
    protocol::{AppCommand, CoreCommand},
    state::{ComposerDocument, ScheduledSendCapability, ScheduledSendHandle, ScheduledSendItem},
};

use crate::{
    i18n::{t, tf},
    sidebar::dispatch,
    store::Store,
};

const TIME_FORMAT: &str = "%Y-%m-%d %H:%M";
/// The time the form offers first: shipping offers ten minutes from now.
pub const DEFAULT_DELAY_MS: u64 = 10 * 60 * 1000;

/// `2026-12-24 18:30` (or with a `T`) in the local time zone, as milliseconds
/// since the Unix epoch.
pub fn parse_local(text: &str) -> Option<u64> {
    let text = text.trim().replacen(' ', "T", 1);
    // A date alone would silently become midnight: a time must be typed.
    if !text.contains('T') {
        return None;
    }
    let text = if text.len() == 16 {
        format!("{text}:00")
    } else {
        text
    };
    let local: jiff::civil::DateTime = text.parse().ok()?;
    let zoned = local.to_zoned_datetime(jiff::tz::TimeZone::system()).ok()?;
    u64::try_from(zoned.timestamp().as_millisecond()).ok()
}

pub fn format_local(ms: u64) -> String {
    i64::try_from(ms)
        .ok()
        .and_then(|ms| jiff::Timestamp::from_millisecond(ms).ok())
        .map(|t| {
            t.to_zoned_datetime(jiff::tz::TimeZone::system())
                .strftime(TIME_FORMAT)
                .to_string()
        })
        .unwrap_or_default()
}

pub fn now_ms() -> u64 {
    u64::try_from(jiff::Timestamp::now().as_millisecond()).unwrap_or_default()
}

/// A time the user may choose: a real moment, later than `now`.
pub fn chosen_time(text: &str, now: u64) -> Option<u64> {
    parse_local(text).filter(|at| *at > now)
}

/// `text` moved by `delta_minutes`, in the same format; unchanged when it is
/// not a time.
pub fn shifted(text: &str, delta_minutes: i64) -> String {
    match parse_local(text) {
        Some(ms) => {
            let delta = delta_minutes * 60_000;
            format_local(u64::try_from((ms as i64).saturating_add(delta)).unwrap_or(ms))
        }
        None => text.to_owned(),
    }
}

/// The notice for the delivery guarantee of the account's scheduling.
pub fn capability_notice(capability: &ScheduledSendCapability) -> Option<SharedString> {
    match *capability {
        ScheduledSendCapability::LocalFallback => Some(t("scheduled.localFallbackNotice")),
        _ => None,
    }
}

fn delivery_label(handle: &ScheduledSendHandle) -> SharedString {
    match handle {
        ScheduledSendHandle::Server { .. } => t("scheduled.serverDelayedEvents"),
        ScheduledSendHandle::Local => t("scheduled.localFallback"),
    }
}

type Confirm = Rc<dyn Fn(u64, &mut Window, &mut App)>;

/// Asks for a time; `on_confirm` gets it as milliseconds since the epoch.
pub fn ask_time(
    title: SharedString,
    initial_ms: u64,
    capability: ScheduledSendCapability,
    on_confirm: impl Fn(u64, &mut Window, &mut App) + 'static,
    window: &mut Window,
    cx: &mut App,
) {
    let on_confirm: Confirm = Rc::new(on_confirm);
    let view = cx.new(|cx| TimeDialog::new(initial_ms, capability, on_confirm, window, cx));
    window.open_dialog(cx, move |dialog, _, _| {
        dialog
            .title(title.clone())
            .w(px(400.))
            .on_ok(|_, _, _| false)
            .child(view.clone())
    });
}

struct TimeDialog {
    time: Entity<InputState>,
    capability: ScheduledSendCapability,
    on_confirm: Confirm,
    focus_pending: bool,
    _subscription: Subscription,
}

impl TimeDialog {
    fn new(
        initial_ms: u64,
        capability: ScheduledSendCapability,
        on_confirm: Confirm,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let time = cx.new(|cx| {
            let mut state = InputState::new(window, cx).placeholder("YYYY-MM-DD HH:MM");
            state.set_value(format_local(initial_ms), window, cx);
            state
        });
        let subscription = cx.subscribe_in(&time, window, |this, input, event, window, cx| {
            match event {
                InputEvent::Change => cx.notify(),
                // Enter that confirms an IME candidate must never submit.
                InputEvent::PressEnter { .. } if !input.update(cx, |i, _| i.is_composing()) => {
                    this.submit(window, cx)
                }
                _ => {}
            }
        });
        Self {
            time,
            capability,
            on_confirm,
            focus_pending: true,
            _subscription: subscription,
        }
    }

    fn value(&self, cx: &App) -> String {
        self.time.read(cx).value().to_string()
    }

    fn shift(&mut self, minutes: i64, window: &mut Window, cx: &mut Context<Self>) {
        let next = shifted(&self.value(cx), minutes);
        self.time
            .update(cx, |input, cx| input.set_value(next, window, cx));
    }

    fn submit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(at) = chosen_time(&self.value(cx), now_ms()) else {
            return;
        };
        let on_confirm = self.on_confirm.clone();
        crate::ui::close_dialog(window, cx);
        on_confirm(at, window, cx);
    }
}

impl Render for TimeDialog {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if std::mem::take(&mut self.focus_pending) {
            self.time.update(cx, |i, cx| i.focus(window, cx));
        }
        let valid = chosen_time(&self.value(cx), now_ms()).is_some();
        let shift =
            |id: &'static str, label: SharedString, minutes: i64, cx: &mut Context<Self>| {
                Button::new(id).small().label(label).on_click(
                    cx.listener(move |this, _, window, cx| this.shift(minutes, window, cx)),
                )
            };
        let notice = capability_notice(&self.capability);
        v_flex()
            .w_full()
            .min_w_0()
            .gap_3()
            .child(
                v_flex()
                    .gap_1()
                    .child(
                        div()
                            .text_sm()
                            .font_weight(FontWeight::MEDIUM)
                            .child(t("scheduled.timeInput")),
                    )
                    .child(Input::new(&self.time)),
            )
            .child(
                h_flex()
                    .gap_1()
                    .flex_wrap()
                    .child(shift(
                        "earlier-hour",
                        t("scheduled.timeEarlierHour"),
                        -60,
                        cx,
                    ))
                    .child(shift(
                        "earlier-ten",
                        t("scheduled.timeEarlierTenMinutes"),
                        -10,
                        cx,
                    ))
                    .child(shift(
                        "later-ten",
                        t("scheduled.timeLaterTenMinutes"),
                        10,
                        cx,
                    ))
                    .child(shift("later-hour", t("scheduled.timeLaterHour"), 60, cx)),
            )
            .when_some(notice, |d, notice| {
                d.child(
                    div()
                        .text_xs()
                        .text_color(cx.theme().muted_foreground)
                        .child(notice),
                )
            })
            .child(
                h_flex()
                    .justify_end()
                    .gap_2()
                    .child(
                        Button::new("schedule-cancel")
                            .label(t("action.cancel"))
                            .on_click(|_, window, cx| crate::ui::close_dialog(window, cx)),
                    )
                    .child(
                        Button::new("schedule-confirm")
                            .primary()
                            .label(t("scheduled.schedule"))
                            .disabled(!valid)
                            .on_click(cx.listener(|this, _, window, cx| this.submit(window, cx))),
                    ),
            )
    }
}

/// The scheduled messages of `room_id`, newest last, as Core lists them.
pub fn items_for_room(
    state: &koushi_gpui_bridge::state::AppState,
    room_id: &str,
) -> Vec<ScheduledSendItem> {
    state.scheduled_sends.items_for_room(room_id)
}

pub fn open_list(store: Entity<Store>, room_id: String, window: &mut Window, cx: &mut App) {
    let view = cx.new(|cx| ScheduledList::new(store, room_id, cx));
    window.open_dialog(cx, move |dialog, _, _| {
        dialog
            .title(t("scheduled.title"))
            .w(px(520.))
            .on_ok(|_, _, _| false)
            .child(view.clone())
    });
}

struct ScheduledList {
    store: Entity<Store>,
    room_id: String,
    _observe: Subscription,
}

impl ScheduledList {
    fn new(store: Entity<Store>, room_id: String, cx: &mut Context<Self>) -> Self {
        let observe = cx.observe(&store, |_, _, cx| cx.notify());
        Self {
            store,
            room_id,
            _observe: observe,
        }
    }

    fn cancel(&mut self, scheduled_id: String, cx: &mut Context<Self>) {
        dispatch(
            &self.store,
            cx,
            "cancel the scheduled message",
            |request_id| {
                CoreCommand::App(AppCommand::CancelScheduledSend {
                    request_id,
                    scheduled_id,
                })
            },
        );
    }

    fn reschedule(&mut self, item: ScheduledSendItem, window: &mut Window, cx: &mut Context<Self>) {
        let capability = self
            .store
            .read(cx)
            .state()
            .scheduled_sends
            .capability
            .clone();
        let store = self.store.clone();
        let document: ComposerDocument = item.composer_document();
        let scheduled_id = item.scheduled_id.clone();
        ask_time(
            t("scheduled.edit"),
            item.send_at_ms,
            capability,
            move |send_at_ms, _, cx| {
                let (scheduled_id, document) = (scheduled_id.clone(), document.clone());
                dispatch(&store, cx, "reschedule the message", |request_id| {
                    CoreCommand::App(AppCommand::RescheduleScheduledSend {
                        request_id,
                        scheduled_id,
                        document,
                        send_at_ms,
                    })
                });
            },
            window,
            cx,
        );
    }
}

impl Render for ScheduledList {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let state = self.store.read(cx).state().clone();
        let items = items_for_room(&state, &self.room_id);
        let notice = capability_notice(&state.scheduled_sends.capability);
        let theme = cx.theme().clone();
        let rows = items.into_iter().enumerate().map(|(index, item)| {
            let body = {
                let text = item.composer_document().plain_body();
                if text.trim().is_empty() {
                    item.body.clone()
                } else {
                    text
                }
            };
            let busy = item.is_dispatching;
            let id = item.scheduled_id.clone();
            let edit_item = item.clone();
            v_flex()
                .id(("scheduled", index))
                .gap_1()
                .p_2()
                .rounded_md()
                .border_1()
                .border_color(theme.border)
                .child(div().text_sm().line_clamp(3).child(body))
                .child(
                    h_flex()
                        .gap_2()
                        .items_center()
                        .child(
                            crate::ui::label(format!(
                                "{} · {}{}",
                                crate::format::moment(item.send_at_ms),
                                delivery_label(&item.handle),
                                if item.thread_root_event_id.is_some() {
                                    format!(" · {}", t("scheduled.threadReply"))
                                } else {
                                    String::new()
                                }
                            ))
                            .text_xs()
                            .text_color(theme.muted_foreground),
                        )
                        .child(
                            Button::new(("scheduled-edit", index))
                                .ghost()
                                .small()
                                .icon(IconName::Calendar)
                                .disabled(busy)
                                .tooltip(t("scheduled.edit"))
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    this.reschedule(edit_item.clone(), window, cx)
                                })),
                        )
                        .child(
                            Button::new(("scheduled-cancel", index))
                                .ghost()
                                .small()
                                .icon(IconName::Delete)
                                .disabled(busy)
                                .tooltip(t("scheduled.cancel"))
                                .on_click(
                                    cx.listener(move |this, _, _, cx| this.cancel(id.clone(), cx)),
                                ),
                        ),
                )
        });
        let rows: Vec<_> = rows.collect();
        v_flex()
            .w_full()
            .min_w_0()
            .gap_2()
            .when_some(notice, |d, notice| {
                d.child(
                    div()
                        .text_xs()
                        .text_color(theme.muted_foreground)
                        .child(notice),
                )
            })
            .when(rows.is_empty(), |d| {
                d.child(
                    div()
                        .py_4()
                        .flex()
                        .justify_center()
                        .text_sm()
                        .text_color(theme.muted_foreground)
                        .child(t("scheduled.panelEmpty")),
                )
            })
            .children(rows)
            .child(
                h_flex().justify_end().child(
                    Button::new("scheduled-close")
                        .label(tf("action.close", &[("title", &t("scheduled.title"))]))
                        .on_click(|_, window, cx| crate::ui::close_dialog(window, cx)),
                ),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[core::prelude::v1::test]
    fn local_time_round_trips_and_accepts_a_t() {
        let ms = parse_local("2026-12-24 18:30").unwrap();
        assert_eq!(format_local(ms), "2026-12-24 18:30");
        assert_eq!(parse_local("2026-12-24T18:30"), Some(ms));
        assert_eq!(parse_local("2026-12-24 18:30:00"), Some(ms));
    }

    #[core::prelude::v1::test]
    fn nonsense_is_not_a_time() {
        for text in ["", "soon", "2026-13-40 99:99", "2026-12-24"] {
            assert_eq!(parse_local(text), None, "{text}");
        }
    }

    #[core::prelude::v1::test]
    fn only_a_later_time_is_chosen() {
        let ms = parse_local("2026-12-24 18:30").unwrap();
        assert_eq!(chosen_time("2026-12-24 18:30", ms - 1), Some(ms));
        assert_eq!(chosen_time("2026-12-24 18:30", ms), None);
    }

    #[core::prelude::v1::test]
    fn shifting_moves_by_minutes_and_leaves_text_alone() {
        assert_eq!(shifted("2026-12-24 18:30", 10), "2026-12-24 18:40");
        assert_eq!(shifted("2026-12-24 18:30", -60), "2026-12-24 17:30");
        assert_eq!(shifted("later", 10), "later");
    }

    #[core::prelude::v1::test]
    fn only_the_local_fallback_gets_a_notice() {
        assert!(capability_notice(&ScheduledSendCapability::LocalFallback).is_some());
        assert!(capability_notice(&ScheduledSendCapability::ServerDelayedEvents).is_none());
        assert!(capability_notice(&ScheduledSendCapability::Unknown).is_none());
    }
}
