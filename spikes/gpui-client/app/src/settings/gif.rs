//! The GIF picker: off until the user turns it on, because using it contacts
//! the provider. The provider key is write-only: it is read from the field,
//! the field is emptied at once, and Core keeps it in the credential store.
//! Nothing here contacts the provider; only the picker, once it exists, does.

use gpui_kit::{
    component::{
        Disableable as _, Sizable as _, button::Button, h_flex, input::InputState,
        radio::RadioGroup, v_flex,
    },
    prelude::FluentBuilder as _,
    *,
};
use koushi_gpui_bridge::{
    protocol::{AppCommand, CoreCommand},
    state::{
        AuthSecret, GifContentRating, GifPickerFailureKind, GifPickerKeyMutation,
        GifPickerSettings, SettingsPatch, SettingsPatchScope,
    },
};

use super::ui;
use crate::{i18n::t, store::Store};

const RATINGS: [(GifContentRating, &str); 4] = [
    (GifContentRating::G, "settings.gifPickerRatingG"),
    (GifContentRating::Pg, "settings.gifPickerRatingPg"),
    (GifContentRating::Pg13, "settings.gifPickerRatingPg13"),
    (GifContentRating::R, "settings.gifPickerRatingR"),
];

pub struct GifPage {
    store: Entity<Store>,
    key: Entity<InputState>,
    has_input: bool,
    _subscriptions: Vec<Subscription>,
}

impl GifPage {
    pub fn new(store: Entity<Store>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let key = ui::secret_input(t("settings.gifPickerApiKey"), window, cx);
        let observe = cx.observe(&store, |_, _, cx| cx.notify());
        let typing = ui::watch_input(
            &key,
            window,
            cx,
            |this, cx| this.has_input = !this.key.read(cx).value().trim().is_empty(),
            |this, window, cx| this.save_key(window, cx),
        );
        Self {
            store,
            key,
            has_input: false,
            _subscriptions: vec![observe, typing],
        }
    }

    fn settings(&self, cx: &App) -> GifPickerSettings {
        self.store
            .read(cx)
            .state()
            .settings
            .values
            .gif_picker
            .clone()
    }

    fn save(&self, settings: GifPickerSettings, cx: &mut App) {
        ui::update_settings(
            &self.store,
            cx,
            SettingsPatch {
                scope: Some(SettingsPatchScope::App),
                gif_picker: Some(settings),
                ..Default::default()
            },
        );
    }

    fn save_key(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let key = ui::take(&self.key, window, cx);
        self.has_input = false;
        let key = key.trim();
        if key.is_empty() {
            return;
        }
        let (provider, secret) = (self.settings(cx).provider, AuthSecret::new(key.to_owned()));
        ui::send(
            &self.store,
            cx,
            t("settings.gifPickerApiKey"),
            move |request_id| {
                CoreCommand::App(AppCommand::SetGifProviderApiKey {
                    request_id,
                    provider,
                    api_key: secret,
                })
            },
        );
        cx.notify();
    }

    fn clear_key(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        ui::take(&self.key, window, cx);
        self.has_input = false;
        let provider = self.settings(cx).provider;
        ui::send(
            &self.store,
            cx,
            t("settings.gifPickerApiKeyRemove"),
            move |request_id| {
                CoreCommand::App(AppCommand::ClearGifProviderApiKey {
                    request_id,
                    provider,
                })
            },
        );
        cx.notify();
    }
}

impl Render for GifPage {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let settings = self.settings(cx);
        let picker = self.store.read(cx).state().gif_picker.clone();
        let busy = matches!(
            picker.key_mutation,
            GifPickerKeyMutation::Saving { .. } | GifPickerKeyMutation::Clearing { .. }
        );
        let status = match picker.key_mutation {
            GifPickerKeyMutation::Saving { .. } => "settings.gifPickerApiKeySaving",
            GifPickerKeyMutation::Clearing { .. } => "settings.gifPickerApiKeyClearing",
            _ if picker.api_key_configured => "settings.gifPickerApiKeySet",
            _ => "settings.gifPickerApiKeyMissing",
        };
        let failure = match picker.key_mutation {
            GifPickerKeyMutation::Failed { failure_kind } => {
                Some(if failure_kind == GifPickerFailureKind::InvalidSecret {
                    "settings.gifPickerErrorInvalidSecret"
                } else {
                    "settings.gifPickerErrorStoreUnavailable"
                })
            }
            _ => None,
        };
        let rating = RATINGS.iter().position(|(r, _)| *r == settings.rating);
        let this = cx.entity();
        crate::ui::section(t("settings.gifPicker"), cx)
            .gap_3()
            .child(crate::ui::muted(t("settings.gifPickerDescription"), cx))
            .child(ui::switch_row(
                "gif-enabled",
                t("settings.gifPickerEnabled"),
                Some(t("settings.gifPickerEnabledHint")),
                settings.enabled,
                {
                    let this = this.clone();
                    move |enabled, _, cx| {
                        this.update(cx, |this, cx| {
                            let mut next = this.settings(cx);
                            next.enabled = enabled;
                            this.save(next, cx);
                        })
                    }
                },
                cx,
            ))
            .child(crate::ui::fact(
                t("settings.gifPickerProvider"),
                t("settings.gifPickerProviderGiphy"),
                cx,
            ))
            .child(
                v_flex()
                    .gap_1()
                    .child(div().text_sm().child(t("settings.gifPickerRating")))
                    .child(
                        RadioGroup::new("gif-rating")
                            .children(RATINGS.map(|(_, id)| t(id)))
                            .selected_index(rating)
                            .on_change(cx.listener(|this, index: &usize, _, cx| {
                                let mut next = this.settings(cx);
                                next.rating = RATINGS[*index].0;
                                this.save(next, cx);
                            })),
                    ),
            )
            .child(ui::labelled(t("settings.gifPickerApiKey"), &self.key, busy))
            .child(crate::ui::muted(t(status), cx))
            .child(crate::ui::muted(t("settings.gifPickerApiKeyHint"), cx))
            .when_some(failure, |this, id| {
                this.child(crate::ui::problem(t(id), cx))
            })
            .child(
                h_flex()
                    .gap_2()
                    .flex_wrap()
                    .child(
                        Button::new("gif-key-save")
                            .small()
                            .disabled(busy || !self.has_input)
                            .label(t("settings.gifPickerApiKeySave"))
                            .on_click(cx.listener(|this, _, window, cx| this.save_key(window, cx))),
                    )
                    .when(picker.api_key_configured, |this| {
                        this.child(
                            Button::new("gif-key-remove")
                                .small()
                                .outline()
                                .disabled(busy)
                                .label(t("settings.gifPickerApiKeyRemove"))
                                .on_click(
                                    cx.listener(|this, _, window, cx| this.clear_key(window, cx)),
                                ),
                        )
                    }),
            )
    }
}
