//! The poll creation dialog. Core validates the poll (`validate_poll_start`);
//! this view only gathers the fields and keeps "Create" off while Core would
//! refuse them.

use gpui_kit::{
    component::{
        ActiveTheme as _, Disableable as _, IconName, Sizable as _, WindowExt as _,
        button::{Button, ButtonVariants as _},
        h_flex,
        input::{Input, InputEvent, InputState},
        radio::RadioGroup,
        v_flex,
    },
    prelude::FluentBuilder as _,
    *,
};
use koushi_gpui_bridge::{
    protocol::{CoreCommand, TimelineCommand, TimelineKey},
    state::{
        POLL_MAX_OPTIONS, POLL_MIN_OPTIONS, PollKind, PollStartInput, ValidatedPollStart,
        validate_poll_start,
    },
};

use crate::{
    i18n::{t, tf},
    sidebar::dispatch,
    store::Store,
};

/// What the user has typed, as Core's validator takes it.
pub fn validated(
    question: &str,
    options: &[String],
    kind: PollKind,
    max_selections: usize,
) -> Option<ValidatedPollStart> {
    // Blank trailing rows are the "add option" spare, not an empty option.
    let options: Vec<String> = options
        .iter()
        .filter(|o| !o.trim().is_empty())
        .cloned()
        .collect();
    let max_selections = u8::try_from(max_selections.clamp(1, options.len().max(1))).ok()?;
    validate_poll_start(PollStartInput {
        question: question.to_owned(),
        options,
        kind,
        max_selections,
    })
    .ok()
}

pub fn open(store: Entity<Store>, key: TimelineKey, window: &mut Window, cx: &mut App) {
    let view = cx.new(|cx| PollDialog::new(store, key, window, cx));
    window.open_dialog(cx, move |dialog, _, _| {
        dialog
            .title(t("poll.dialogTitle"))
            .w(px(460.))
            .on_ok(|_, _, _| false)
            .child(view.clone())
    });
}

struct PollDialog {
    store: Entity<Store>,
    key: TimelineKey,
    question: Entity<InputState>,
    options: Vec<Entity<InputState>>,
    kind: PollKind,
    max_selections: usize,
    focus_pending: bool,
    _subscriptions: Vec<Subscription>,
}

impl PollDialog {
    fn new(
        store: Entity<Store>,
        key: TimelineKey,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let question =
            cx.new(|cx| InputState::new(window, cx).placeholder(t("poll.questionPlaceholder")));
        let mut this = Self {
            store,
            key,
            question: question.clone(),
            options: Vec::new(),
            kind: PollKind::Disclosed,
            max_selections: 1,
            focus_pending: true,
            _subscriptions: Vec::new(),
        };
        let sub = cx.subscribe_in(&question, window, Self::on_input);
        this._subscriptions.push(sub);
        for _ in 0..POLL_MIN_OPTIONS {
            this.add_option(window, cx);
        }
        this
    }

    fn on_input(
        &mut self,
        input: &Entity<InputState>,
        event: &InputEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event {
            InputEvent::Change => cx.notify(),
            // Enter that confirms an IME candidate must never submit.
            InputEvent::PressEnter { .. } if !input.update(cx, |i, _| i.is_composing()) => {
                self.submit(window, cx)
            }
            _ => {}
        }
    }

    fn add_option(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.options.len() >= POLL_MAX_OPTIONS {
            return;
        }
        let index = self.options.len() + 1;
        let placeholder = tf("poll.optionPlaceholder", &[("index", &index.to_string())]);
        let input = cx.new(|cx| InputState::new(window, cx).placeholder(placeholder));
        let sub = cx.subscribe_in(&input, window, Self::on_input);
        self._subscriptions.push(sub);
        self.options.push(input);
        cx.notify();
    }

    fn remove_option(&mut self, index: usize, cx: &mut Context<Self>) {
        if self.options.len() > POLL_MIN_OPTIONS && index < self.options.len() {
            self.options.remove(index);
            self.max_selections = self.max_selections.min(self.options.len());
            cx.notify();
        }
    }

    fn texts(&self, cx: &App) -> (String, Vec<String>) {
        (
            self.question.read(cx).value().to_string(),
            self.options
                .iter()
                .map(|o| o.read(cx).value().to_string())
                .collect(),
        )
    }

    fn validated(&self, cx: &App) -> Option<ValidatedPollStart> {
        let (question, options) = self.texts(cx);
        validated(&question, &options, self.kind, self.max_selections)
    }

    fn submit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(poll) = self.validated(cx) else {
            return;
        };
        let key = self.key.clone();
        dispatch(&self.store, cx, "create the poll", |request_id| {
            CoreCommand::Timeline(TimelineCommand::StartPoll {
                request_id,
                key,
                question: poll.question,
                options: poll.options,
                kind: poll.kind,
                max_selections: poll.max_selections,
            })
        });
        window.close_dialog(cx);
    }
}

fn label(text: SharedString) -> Div {
    div().text_sm().font_weight(FontWeight::MEDIUM).child(text)
}

impl Render for PollDialog {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if std::mem::take(&mut self.focus_pending) {
            self.question.update(cx, |i, cx| i.focus(window, cx));
        }
        let valid = self.validated(cx).is_some();
        let filled = self
            .options
            .iter()
            .filter(|o| !o.read(cx).value().trim().is_empty())
            .count();
        let can_remove = self.options.len() > POLL_MIN_OPTIONS;
        let can_add = self.options.len() < POLL_MAX_OPTIONS;
        let max = self.max_selections;
        let max_limit = filled.max(1);
        let rows = self.options.iter().enumerate().map(|(index, input)| {
            h_flex()
                .gap_2()
                .items_center()
                .child(div().flex_1().min_w_0().child(Input::new(input)))
                .child(
                    Button::new(("poll-remove", index))
                        .ghost()
                        .small()
                        .icon(IconName::Close)
                        .disabled(!can_remove)
                        .tooltip(tf(
                            "poll.removeOption",
                            &[("index", &(index + 1).to_string())],
                        ))
                        .on_click(cx.listener(move |this, _, _, cx| this.remove_option(index, cx))),
                )
        });
        v_flex()
            .w_full()
            .min_w_0()
            .gap_3()
            .child(
                v_flex()
                    .gap_1()
                    .child(label(t("poll.questionLabel")))
                    .child(Input::new(&self.question)),
            )
            .child(
                v_flex()
                    .gap_1()
                    .child(label(t("poll.optionsLabel")))
                    .children(rows)
                    .child(
                        Button::new("poll-add")
                            .ghost()
                            .small()
                            .icon(IconName::Plus)
                            .label(t("poll.addOption"))
                            .disabled(!can_add)
                            .on_click(
                                cx.listener(|this, _, window, cx| this.add_option(window, cx)),
                            ),
                    ),
            )
            .child(
                v_flex().gap_1().child(label(t("poll.kindLabel"))).child(
                    RadioGroup::new("poll-kind")
                        .children([t("poll.kindDisclosed"), t("poll.kindUndisclosed")])
                        .selected_index(Some(usize::from(self.kind == PollKind::Undisclosed)))
                        .on_change(cx.listener(|this, index: &usize, _, cx| {
                            this.kind = if *index == 1 {
                                PollKind::Undisclosed
                            } else {
                                PollKind::Disclosed
                            };
                            cx.notify();
                        })),
                ),
            )
            .child(
                h_flex()
                    .gap_2()
                    .items_center()
                    .child(label(t("poll.maxSelectionsLabel")))
                    .child(
                        Button::new("poll-max-less")
                            .ghost()
                            .small()
                            .icon(IconName::Minus)
                            .disabled(max <= 1)
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.max_selections = this.max_selections.saturating_sub(1).max(1);
                                cx.notify();
                            })),
                    )
                    .child(
                        div()
                            .min_w(rems(1.5))
                            .flex()
                            .justify_center()
                            .child(max.min(max_limit).to_string()),
                    )
                    .child(
                        Button::new("poll-max-more")
                            .ghost()
                            .small()
                            .icon(IconName::Plus)
                            .disabled(max >= max_limit)
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.max_selections += 1;
                                cx.notify();
                            })),
                    ),
            )
            .when(self.kind == PollKind::Undisclosed, |d| {
                d.child(
                    div()
                        .text_xs()
                        .text_color(cx.theme().muted_foreground)
                        .child(t("poll.undisclosedNotice")),
                )
            })
            .child(
                h_flex()
                    .justify_end()
                    .gap_2()
                    .child(
                        Button::new("poll-cancel")
                            .label(t("action.cancel"))
                            .on_click(|_, window, cx| window.close_dialog(cx)),
                    )
                    .child(
                        Button::new("poll-create")
                            .primary()
                            .label(t("poll.createSubmit"))
                            .disabled(!valid)
                            .on_click(cx.listener(|this, _, window, cx| this.submit(window, cx))),
                    ),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn opts(items: &[&str]) -> Vec<String> {
        items.iter().map(|s| s.to_string()).collect()
    }

    #[core::prelude::v1::test]
    fn needs_a_question_and_two_filled_options() {
        assert!(validated("Lunch?", &opts(&["a", "b"]), PollKind::Disclosed, 1).is_some());
        assert!(validated("", &opts(&["a", "b"]), PollKind::Disclosed, 1).is_none());
        assert!(validated("Lunch?", &opts(&["a", ""]), PollKind::Disclosed, 1).is_none());
        assert!(validated("Lunch?", &opts(&["a", "b", ""]), PollKind::Disclosed, 1).is_some());
    }

    #[core::prelude::v1::test]
    fn max_selections_is_bounded_by_the_filled_options() {
        let poll = validated("Q", &opts(&["a", "b", "c"]), PollKind::Undisclosed, 9).unwrap();
        assert_eq!(poll.max_selections, 3);
        assert_eq!(poll.kind, PollKind::Undisclosed);
        let poll = validated("Q", &opts(&["a", "b"]), PollKind::Disclosed, 0).unwrap();
        assert_eq!(poll.max_selections, 1);
    }
}
