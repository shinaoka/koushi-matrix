//! Messages waiting to be sent later: cancel, change the text or the time.

use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    component::{
        ActiveTheme as _, Disableable as _, Sizable as _,
        button::{Button, ButtonVariants as _},
        h_flex,
        input::{Input, InputEvent, InputState},
        v_flex,
    },
    *,
};
use koushi_gpui_bridge::{
    protocol::{AppCommand, CoreCommand},
    state::{
        ComposerDocument, MentionSurface, ScheduledSendCapability, ScheduledSendHandle,
        ScheduledSendItem, ScheduledSendsListState, ScheduledSendsScope,
    },
};

use super::ui::body;
use crate::composer::{
    document,
    field::{FieldEvent, FieldOptions, MessageField},
};
use crate::ui::{note, problem};
use crate::{i18n::t, sidebar::dispatch, store::Store};

const FORMAT: &str = "%Y-%m-%d %H:%M";

/// A local "YYYY-MM-DD HH:MM" as epoch milliseconds.
pub fn parse_local(text: &str) -> Option<u64> {
    let civil = jiff::civil::DateTime::strptime(FORMAT, text.trim()).ok()?;
    let zoned = civil.to_zoned_datetime(jiff::tz::TimeZone::system()).ok()?;
    u64::try_from(zoned.timestamp().as_millisecond()).ok()
}

/// The text `parse_local` reads back.
pub fn format_local(ms: u64) -> String {
    i64::try_from(ms)
        .ok()
        .and_then(|ms| jiff::Timestamp::from_millisecond(ms).ok())
        .map(|stamp| {
            stamp
                .to_zoned_datetime(jiff::tz::TimeZone::system())
                .strftime(FORMAT)
                .to_string()
        })
        .unwrap_or_default()
}

struct Editing {
    id: String,
    original_document: ComposerDocument,
    /// `original_document` as the field gives it back when it is left alone.
    unchanged: ComposerDocument,
    text: Entity<MessageField>,
    time: Entity<InputState>,
    invalid: bool,
    /// A file was pasted into the body box, which cannot hold attachments.
    files_refused: bool,
}

pub struct ScheduledPanel {
    store: Entity<Store>,
    editing: Option<Editing>,
    /// Tells the field of one edit from that of the next.
    edits: usize,
    _subscriptions: Vec<Subscription>,
}

impl ScheduledPanel {
    pub fn new(store: Entity<Store>, cx: &mut Context<Self>) -> Self {
        let scope = match store.read(cx).state().navigation.active_space_id.clone() {
            Some(space_id) => ScheduledSendsScope::Space { space_id },
            None => ScheduledSendsScope::Home,
        };
        dispatch(&store, cx, "load the scheduled messages", |request_id| {
            CoreCommand::App(AppCommand::OpenScheduledSendsList { request_id, scope })
        });
        let observe = cx.observe(&store, |_, _, cx| cx.notify());
        let release = cx.on_release(|this, cx| {
            dispatch(
                &this.store,
                cx,
                "close the scheduled messages",
                |request_id| CoreCommand::App(AppCommand::CloseScheduledSendsList { request_id }),
            );
        });
        Self {
            store,
            editing: None,
            edits: 0,
            _subscriptions: vec![observe, release],
        }
    }

    fn cancel(&self, scheduled_id: String, cx: &mut Context<Self>) {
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

    fn edit(&mut self, item: &ScheduledSendItem, window: &mut Window, cx: &mut Context<Self>) {
        self.edits += 1;
        let original = item.composer_document();
        let options = FieldOptions {
            index: self.edits,
            room_id: item.room_id.clone(),
            surface: match item.thread_root_event_id {
                Some(_) => MentionSurface::Thread,
                None => MentionSurface::Main,
            },
            placeholder: t("scheduled.bodyInput"),
            rows: (2, 8),
            files: false,
            report_keys: false,
        };
        let text = cx.new(|cx| {
            let mut field = MessageField::new(self.store.clone(), options, window, cx);
            field.set_content(document::to_content(&original), window, cx);
            field
        });
        let unchanged = text.read(cx).document(cx);
        let enter = cx.subscribe(&text, |this, _, event, cx| match event {
            FieldEvent::Submit => this.save(cx),
            FieldEvent::FilesRefused => {
                if let Some(editing) = &mut this.editing {
                    editing.files_refused = true;
                }
                cx.notify();
            }
            FieldEvent::Changed => {
                if let Some(editing) = &mut this.editing
                    && std::mem::replace(&mut editing.files_refused, false)
                {
                    cx.notify();
                }
            }
            _ => {}
        });
        self._subscriptions.push(enter);
        text.update(cx, |field, cx| field.focus(window, cx));
        let when = format_local(item.send_at_ms);
        let time = cx.new(|cx| {
            let mut state = InputState::new(window, cx).placeholder(t("scheduled.timeInput"));
            state.set_value(when, window, cx);
            state
        });
        let typing = cx.subscribe_in(&time, window, |this, input, event, _, cx| match event {
            InputEvent::PressEnter { .. } if !input.update(cx, |i, _| i.is_composing()) => {
                this.save(cx)
            }
            InputEvent::Change => {
                if let Some(editing) = &mut this.editing {
                    editing.invalid = false;
                }
                cx.notify();
            }
            _ => {}
        });
        self._subscriptions.push(typing);
        self.editing = Some(Editing {
            id: item.scheduled_id.clone(),
            original_document: original,
            unchanged,
            text,
            time,
            invalid: false,
            files_refused: false,
        });
        cx.notify();
    }

    fn shift(&mut self, minutes: i64, window: &mut Window, cx: &mut Context<Self>) {
        let Some(editing) = &self.editing else {
            return;
        };
        let Some(ms) = parse_local(&editing.time.read(cx).value()) else {
            return;
        };
        let shifted = (ms as i64 + minutes * 60_000).max(0) as u64;
        let text = format_local(shifted);
        editing
            .time
            .update(cx, |input, cx| input.set_value(text, window, cx));
    }

    fn save(&mut self, cx: &mut Context<Self>) {
        let Some(editing) = &mut self.editing else {
            return;
        };
        let Some(send_at_ms) = parse_local(&editing.time.read(cx).value()) else {
            editing.invalid = true;
            cx.notify();
            return;
        };
        let document = editing.text.read(cx).document(cx);
        if document.is_empty() {
            editing.invalid = true;
            cx.notify();
            return;
        }
        // Text left alone keeps its formatting.
        let document = if document == editing.unchanged {
            editing.original_document.clone()
        } else {
            document
        };
        let scheduled_id = editing.id.clone();
        self.editing = None;
        dispatch(&self.store, cx, "reschedule the message", |request_id| {
            CoreCommand::App(AppCommand::RescheduleScheduledSend {
                request_id,
                scheduled_id,
                document,
                send_at_ms,
            })
        });
        cx.notify();
    }
}

impl Render for ScheduledPanel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let state = self.store.read(cx).state().clone();
        let muted = cx.theme().muted_foreground;
        let view = body("scheduled-panel");
        let ScheduledSendsListState::Open {
            capability, items, ..
        } = &state.scheduled_sends_list
        else {
            return view.child(note(t("room.settingsLoading"), cx));
        };
        if items.is_empty() {
            return view.child(note(t("scheduled.panelEmpty"), cx));
        }
        let local = items
            .iter()
            .any(|i| matches!(i.handle, ScheduledSendHandle::Local));
        let mut view = view.p_0().gap_0();
        if local || *capability == ScheduledSendCapability::LocalFallback {
            view = view.child(
                div()
                    .p_3()
                    .text_xs()
                    .text_color(muted)
                    .child(t("scheduled.localFallbackNotice")),
            );
        }
        for item in items {
            let room = state
                .rooms
                .iter()
                .find(|room| room.room_id == item.room_id)
                .map(|room| room.display_label.clone())
                .unwrap_or_else(|| item.room_id.clone());
            let delivery = t(match item.handle {
                ScheduledSendHandle::Local => "scheduled.localFallback",
                ScheduledSendHandle::Server { .. } => "scheduled.serverDelayedEvents",
            });
            let editing = self
                .editing
                .as_ref()
                .filter(|editing| editing.id == item.scheduled_id);
            let id = item.scheduled_id.clone();
            let cancel_id = id.clone();
            let item_for_edit = item.clone();
            view = view.child(
                v_flex()
                    .flex_none()
                    .w_full()
                    .p_3()
                    .gap_2()
                    .border_b_1()
                    .border_color(cx.theme().border)
                    .child(
                        h_flex()
                            .gap_2()
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .truncate()
                                    .text_sm()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child(room),
                            )
                            .when(item.thread_root_event_id.is_some(), |this| {
                                this.child(
                                    div()
                                        .text_xs()
                                        .text_color(muted)
                                        .child(t("scheduled.threadReply")),
                                )
                            }),
                    )
                    .child(div().text_xs().text_color(muted).child(format!(
                        "{} · {}{}",
                        format_local(item.send_at_ms),
                        delivery,
                        if item.is_dispatching {
                            format!(" · {}", t("action.sending"))
                        } else {
                            String::new()
                        }
                    )))
                    .child(match editing {
                        None => div()
                            .text_sm()
                            .line_clamp(4)
                            .child(item.body.clone())
                            .into_any_element(),
                        Some(editing) => v_flex()
                            .gap_2()
                            .child(editing.text.clone())
                            .child(Input::new(&editing.time))
                            .child(
                                h_flex().flex_wrap().gap_1().children(
                                    [
                                        (-60, "scheduled.timeEarlierHour"),
                                        (-10, "scheduled.timeEarlierTenMinutes"),
                                        (10, "scheduled.timeLaterTenMinutes"),
                                        (60, "scheduled.timeLaterHour"),
                                    ]
                                    .map(|(minutes, label)| {
                                        Button::new(SharedString::from(label))
                                            .xsmall()
                                            .label(t(label))
                                            .on_click(cx.listener(move |this, _, window, cx| {
                                                this.shift(minutes, window, cx)
                                            }))
                                    }),
                                ),
                            )
                            .when(editing.invalid, |this| {
                                this.child(problem(t("room.operationFailed"), cx))
                            })
                            .when(editing.files_refused, |this| {
                                this.child(
                                    crate::ui::muted(t("scheduled.attachmentsUnsupported"), cx)
                                        .id("sched-files-refused")
                                        .test_support(),
                                )
                            })
                            .into_any_element(),
                    })
                    .child(
                        h_flex()
                            .justify_end()
                            .gap_2()
                            .when(editing.is_some(), |this| {
                                this.child(
                                    Button::new(SharedString::from(format!("sched-abort-{id}")))
                                        .small()
                                        .label(t("action.cancel"))
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.editing = None;
                                            cx.notify();
                                        })),
                                )
                                .child(
                                    Button::new(SharedString::from(format!("sched-save-{id}")))
                                        .small()
                                        .primary()
                                        .label(t("scheduled.save"))
                                        .on_click(cx.listener(|this, _, _, cx| this.save(cx))),
                                )
                            })
                            .when(editing.is_none(), |this| {
                                this.child(
                                    Button::new(SharedString::from(format!("sched-edit-{id}")))
                                        .small()
                                        .label(t("scheduled.edit"))
                                        .disabled(item.is_dispatching)
                                        .on_click(cx.listener(move |this, _, window, cx| {
                                            this.edit(&item_for_edit, window, cx)
                                        })),
                                )
                                .child(
                                    Button::new(SharedString::from(format!(
                                        "sched-cancel-{cancel_id}"
                                    )))
                                    .small()
                                    .danger()
                                    .label(t("scheduled.cancel"))
                                    .disabled(item.is_dispatching)
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.cancel(cancel_id.clone(), cx)
                                    })),
                                )
                            }),
                    ),
            );
        }
        view
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[core::prelude::v1::test]
    fn local_times_round_trip_to_the_minute() {
        let ms = parse_local("2031-03-04 05:06").expect("valid");
        assert_eq!(format_local(ms), "2031-03-04 05:06");
        assert_eq!(ms % 60_000, 0);
    }

    #[core::prelude::v1::test]
    fn bad_times_are_refused() {
        assert_eq!(parse_local(""), None);
        assert_eq!(parse_local("tomorrow"), None);
        assert_eq!(parse_local("2031-13-04 05:06"), None);
    }
}
