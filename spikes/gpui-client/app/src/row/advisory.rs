//! The dialog behind the mark beside a sender who has unconfirmed devices: a
//! message that tells them so, written in a language of the user's choice, and
//! a way to the profile. Nothing is sent unless the user chooses to.

use gpui_kit::{
    component::{
        ActiveTheme as _, Disableable as _, IndexPath, WindowExt as _,
        button::{Button, ButtonVariants as _},
        h_flex,
        select::{Select, SelectEvent, SelectItem, SelectState},
        v_flex,
    },
    *,
};
use koushi_gpui_bridge::{
    protocol::{
        CoreCommand, CoreEvent, DirectMessageMissingPolicy, RequestId, RoomCommand, RoomEvent,
    },
    state::{ComposerDocument, ComposerInline},
};

use crate::{
    i18n::{self, t, tf, tf_in},
    store::{Store, StoreEvent},
};

/// The languages a message can be written in, with the catalogue text naming each.
const LOCALES: [(&str, &str); 5] = [
    ("en", "settings.languageEnglish"),
    ("ja", "settings.languageJapanese"),
    ("zh-Hans", "settings.languageSimplifiedChinese"),
    ("zh-Hant", "settings.languageTraditionalChinese"),
    ("ko", "settings.languageKorean"),
];

#[derive(Clone)]
struct Choice(usize);

impl SelectItem for Choice {
    type Value = &'static str;

    fn title(&self) -> SharedString {
        t(LOCALES[self.0].1)
    }

    fn value(&self) -> &Self::Value {
        &LOCALES[self.0].0
    }
}

/// The message, in `tag`'s language; the user's own when it is one of them.
fn advisory_text(name: &str, tag: &str) -> SharedString {
    tf_in(tag, "dm.unverifiedDeviceAdvisory", &[("name", name)])
}

fn default_choice() -> usize {
    let own = i18n::language_tag();
    LOCALES.iter().position(|(tag, _)| *tag == own).unwrap_or(0)
}

#[derive(Clone, Copy, PartialEq)]
enum Phase {
    Advise,
    ConfirmCreate,
    KeptExisting,
}

pub(crate) struct Advisory {
    store: Entity<Store>,
    room_id: String,
    user_id: String,
    name: String,
    locale: &'static str,
    select: Entity<SelectState<Vec<Choice>>>,
    phase: Phase,
    /// The request whose answer the dialog waits for.
    pending: Option<RequestId>,
    _subscriptions: Vec<Subscription>,
}

pub(crate) fn open(
    store: Entity<Store>,
    room_id: String,
    user_id: String,
    name: String,
    window: &mut Window,
    cx: &mut App,
) {
    let view = cx.new(|cx| Advisory::new(store, room_id, user_id, name, window, cx));
    window.open_dialog(cx, move |dialog, _, _| {
        dialog
            .title(t("people.unverifiedDevices.tooltipTitle"))
            .w(px(440.))
            .on_ok(|_, _, _| false)
            .child(view.clone())
    });
}

impl Advisory {
    fn new(
        store: Entity<Store>,
        room_id: String,
        user_id: String,
        name: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let first = default_choice();
        let select = cx.new(|cx| {
            SelectState::new(
                (0..LOCALES.len()).map(Choice).collect(),
                Some(IndexPath::new(first)),
                window,
                cx,
            )
        });
        let chosen = cx.subscribe(&select, |this, _, event, cx| {
            if let SelectEvent::Confirm(Some(tag)) = event {
                this.locale = *tag;
                cx.notify();
            }
        });
        let answers = cx.subscribe_in(&store, window, |this, _, event, window, cx| {
            this.answer(event, window, cx)
        });
        Self {
            store,
            room_id,
            user_id,
            name,
            locale: LOCALES[first].0,
            select,
            phase: Phase::Advise,
            pending: None,
            _subscriptions: vec![chosen, answers],
        }
    }

    fn start(&mut self, create: bool, cx: &mut Context<Self>) {
        let user_id = self.user_id.clone();
        let missing = if create {
            DirectMessageMissingPolicy::Create
        } else {
            DirectMessageMissingPolicy::Report
        };
        self.pending = Some(self.store.update(cx, |store, _| {
            let request = store.bridge().send(|request_id| {
                CoreCommand::Room(RoomCommand::StartDirectMessage {
                    request_id,
                    user_id,
                    missing,
                })
            });
            store.watch(request, "start the conversation");
            request
        }));
        cx.notify();
    }

    /// Core's answer to the direct-message request: the chat is there (the
    /// window selects it), none exists, or it failed.
    fn answer(&mut self, event: &StoreEvent, window: &mut Window, cx: &mut Context<Self>) {
        match event {
            StoreEvent::Core(CoreEvent::Room(RoomEvent::DirectMessageStarted {
                request_id,
                room_id,
            })) if Some(*request_id) == self.pending => {
                self.pending = None;
                // A draft that is there stays: it is the user's.
                let occupied = self
                    .store
                    .read(cx)
                    .state()
                    .composer_drafts
                    .rooms
                    .get(room_id)
                    .is_some_and(|draft| !draft.is_empty());
                if occupied {
                    self.phase = Phase::KeptExisting;
                    cx.notify();
                    return;
                }
                let document = ComposerDocument::new(vec![ComposerInline::Text {
                    text: advisory_text(&self.name, self.locale).to_string(),
                }]);
                let room_id = room_id.clone();
                self.store.update(cx, |store, _| {
                    store.bridge().seed_composer_draft(room_id, document)
                });
                crate::ui::close_dialog(window, cx);
            }
            StoreEvent::Core(CoreEvent::Room(RoomEvent::DirectMessageMissing { request_id }))
                if Some(*request_id) == self.pending =>
            {
                self.pending = None;
                self.phase = Phase::ConfirmCreate;
                cx.notify();
            }
            StoreEvent::Failed { request_id, .. } if Some(*request_id) == self.pending => {
                // The window shows why.
                self.pending = None;
                cx.notify();
            }
            _ => {}
        }
    }
}

impl Render for Advisory {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (busy, name) = (self.pending.is_some(), self.name.clone());
        let theme = cx.theme().clone();
        let cancel = Button::new("advisory-cancel")
            .label(t("action.cancel"))
            .disabled(busy)
            .on_click(|_, window, cx| crate::ui::close_dialog(window, cx));
        let body = v_flex().w_full().min_w_0().gap_3();
        match self.phase {
            Phase::ConfirmCreate => body
                .child(div().font_weight(FontWeight::SEMIBOLD).child(tf(
                    "people.unverifiedDevices.createDmTitle",
                    &[("name", &name)],
                )))
                .child(tf(
                    "people.unverifiedDevices.createDmBody",
                    &[("name", &name)],
                ))
                .child(
                    h_flex()
                        .justify_end()
                        .gap_2()
                        .flex_wrap()
                        .child(cancel)
                        .child(
                            Button::new("advisory-create")
                                .primary()
                                .label(t("people.unverifiedDevices.createDmConfirm"))
                                .disabled(busy)
                                .on_click(cx.listener(|this, _, _, cx| this.start(true, cx))),
                        ),
                ),
            Phase::KeptExisting => body
                .child(t("people.unverifiedDevices.keptExistingDraft"))
                .child(
                    h_flex().justify_end().child(
                        Button::new("advisory-done")
                            .primary()
                            .label(t("action.done"))
                            .on_click(|_, window, cx| crate::ui::close_dialog(window, cx)),
                    ),
                ),
            Phase::Advise => {
                let (room_id, user_id) = (self.room_id.clone(), self.user_id.clone());
                body.child(tf(
                    "people.unverifiedDevices.tooltipBody",
                    &[("name", &name)],
                ))
                .child(
                    v_flex()
                        .gap_1()
                        .child(crate::ui::muted(
                            t("people.unverifiedDevices.advisoryLanguage"),
                            cx,
                        ))
                        .child(
                            div().w_full().child(
                                Select::new(&self.select)
                                    .id("advisory-language")
                                    .accessibility_label(t(
                                        "people.unverifiedDevices.advisoryLanguage",
                                    )),
                            ),
                        ),
                )
                .child(
                    v_flex()
                        .gap_1()
                        .p_3()
                        .rounded(px(8.))
                        .border_1()
                        .border_color(theme.border)
                        .bg(theme.muted)
                        .child(crate::ui::muted(
                            t("people.unverifiedDevices.advisoryPreview"),
                            cx,
                        ))
                        .child(
                            div()
                                .min_w_0()
                                .text_sm()
                                .child(advisory_text(&name, self.locale)),
                        ),
                )
                .child(
                    h_flex()
                        .justify_end()
                        .gap_2()
                        .flex_wrap()
                        .child(cancel)
                        .child(
                            Button::new("advisory-info")
                                .label(t("people.unverifiedDevices.openUserInfo"))
                                .disabled(busy)
                                .on_click(move |_, window, cx| {
                                    crate::ui::close_dialog(window, cx);
                                    super::links::open_profile(&room_id, &user_id, cx);
                                }),
                        )
                        .child(
                            Button::new("advisory-send")
                                .primary()
                                .label(t("people.unverifiedDevices.sendAdvisory"))
                                .disabled(busy)
                                .on_click(cx.listener(|this, _, _, cx| this.start(false, cx))),
                        ),
                )
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::prelude::v1::test;

    #[test]
    fn the_message_is_written_in_the_chosen_language_and_names_the_person() {
        let english = advisory_text("Member 1", "en");
        assert!(english.contains("Member 1"));
        for (tag, label) in LOCALES {
            let text = advisory_text("Member 1", tag);
            assert!(text.contains("Member 1"), "{tag}");
            assert!(!t(label).is_empty());
            assert!(tag == "en" || text != english, "{tag}");
        }
        // An unknown tag falls back to English.
        assert_eq!(advisory_text("Member 1", "xx"), english);
    }
}
