//! Profile, appearance and session information.

use gpui_kit::{
    component::{
        ActiveTheme as _, Disableable as _, Theme, ThemeMode, WindowExt as _,
        button::{Button, ButtonVariant, ButtonVariants as _},
        h_flex,
        input::{Input, InputEvent, InputState},
        radio::RadioGroup,
        v_flex,
    },
    *,
};
use koushi_gpui_bridge::{
    protocol::{AccountCommand, AppCommand, CoreCommand},
    state::{AppearanceSettings, ProfileUpdateState, SessionState, SettingsPatch, ThemePreference},
};

use crate::{
    sidebar::{Sidebar, dispatch},
    store::Store,
};

const THEMES: [(ThemePreference, &str); 3] = [
    (ThemePreference::System, "System"),
    (ThemePreference::Light, "Light"),
    (ThemePreference::Dark, "Dark"),
];

/// Text scales, with 1.0 at index `DEFAULT_ZOOM`.
const ZOOM_STEPS: [f32; 6] = [0.8, 0.9, 1.0, 1.15, 1.3, 1.5];
const DEFAULT_ZOOM: usize = 2;

/// The zoom step and the sizes it scales, as the theme had them at the start.
struct Zoom {
    index: usize,
    font: Pixels,
    mono: Pixels,
}

impl Global for Zoom {}

fn zoom_state(cx: &mut App) -> &mut Zoom {
    if !cx.has_global::<Zoom>() {
        let theme = cx.theme();
        let zoom = Zoom {
            index: DEFAULT_ZOOM,
            font: theme.font_size,
            mono: theme.mono_font_size,
        };
        cx.set_global(zoom);
    }
    cx.global_mut::<Zoom>()
}

/// Sets the text size of the whole window through the theme.
pub fn reapply_zoom(cx: &mut App) {
    let Zoom { index, font, mono } = {
        let zoom = zoom_state(cx);
        Zoom {
            index: zoom.index,
            font: zoom.font,
            mono: zoom.mono,
        }
    };
    let scale = ZOOM_STEPS[index];
    Theme::update(cx, |theme| {
        theme.font_size = font * scale;
        theme.mono_font_size = mono * scale;
    });
    cx.refresh_windows();
}

fn zoom_to(index: usize, cx: &mut App) {
    zoom_state(cx).index = index.min(ZOOM_STEPS.len() - 1);
    reapply_zoom(cx);
}

pub fn zoom_in(cx: &mut App) {
    let index = zoom_state(cx).index;
    zoom_to(index + 1, cx);
}

pub fn zoom_out(cx: &mut App) {
    let index = zoom_state(cx).index;
    zoom_to(index.saturating_sub(1), cx);
}

pub fn zoom_reset(cx: &mut App) {
    zoom_to(DEFAULT_ZOOM, cx);
}

/// Applies Core's appearance preference to the window theme. Call it when the
/// session becomes ready and whenever `settings.values.appearance` changes.
pub fn apply_theme(preference: ThemePreference, window: &mut Window, cx: &mut App) {
    match preference {
        ThemePreference::System => Theme::sync_system_appearance(Some(window), cx),
        ThemePreference::Light => Theme::change(ThemeMode::Light, Some(window), cx),
        ThemePreference::Dark => Theme::change(ThemeMode::Dark, Some(window), cx),
    }
    reapply_zoom(cx);
}

/// Asks before signing out, naming what is lost.
pub fn confirm_sign_out(store: Entity<Store>, window: &mut Window, cx: &mut App) {
    window.open_alert_dialog(cx, move |dialog, _, _| {
        let store = store.clone();
        dialog
            .title("Sign out?")
            .description(
                "Messages that are still sending and encryption keys that are not backed up \
                 or saved in your recovery key are lost on this device.",
            )
            .ok_text("Sign out")
            .ok_variant(ButtonVariant::Danger)
            .show_cancel(true)
            .on_ok(move |_, window, cx| {
                Sidebar::sign_out(&store, cx);
                window.close_all_dialogs(cx);
                true
            })
    });
}

pub struct SettingsDialog {
    store: Entity<Store>,
    name: Entity<InputState>,
    initial_name: String,
    _subscriptions: Vec<Subscription>,
}

impl SettingsDialog {
    pub fn open(store: Entity<Store>, window: &mut Window, cx: &mut App) -> Entity<Self> {
        let view = cx.new(|cx| Self::new(store, window, cx));
        let content = view.clone();
        window.open_dialog(cx, move |dialog, _, _| {
            dialog
                .title("Settings")
                .w(px(460.))
                .on_ok(|_, _, _| false)
                .child(content.clone())
        });
        view
    }

    pub fn new(store: Entity<Store>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let initial_name = store
            .read(cx)
            .state()
            .profile
            .own
            .display_name
            .clone()
            .unwrap_or_default();
        let name = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("Display name")
                .default_value(initial_name.clone())
        });
        let observe = cx.observe(&store, |_, _, cx| cx.notify());
        let typing = cx.subscribe_in(&name, window, |this, input, event, _, cx| match event {
            InputEvent::Change => cx.notify(),
            InputEvent::PressEnter { .. } if !input.update(cx, |input, _| input.is_composing()) => {
                this.save_name(cx)
            }
            _ => {}
        });
        Self {
            store,
            name,
            initial_name,
            _subscriptions: vec![observe, typing],
        }
    }

    fn save_name(&mut self, cx: &mut Context<Self>) {
        let name = self.name.read(cx).value().trim().to_owned();
        if name == self.initial_name {
            return;
        }
        self.initial_name = name.clone();
        dispatch(&self.store, cx, "save the display name", |request_id| {
            CoreCommand::Account(AccountCommand::SetDisplayName {
                request_id,
                display_name: (!name.is_empty()).then_some(name),
            })
        });
        cx.notify();
    }

    fn set_theme(
        &mut self,
        preference: ThemePreference,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let density = self
            .store
            .read(cx)
            .state()
            .settings
            .values
            .appearance
            .density
            .clone();
        apply_theme(preference.clone(), window, cx);
        dispatch(&self.store, cx, "save the appearance", |request_id| {
            CoreCommand::App(AppCommand::UpdateSettings {
                request_id,
                patch: SettingsPatch {
                    appearance: Some(AppearanceSettings {
                        theme: preference,
                        density,
                    }),
                    ..Default::default()
                },
            })
        });
    }
}

fn section(title: &'static str, cx: &App) -> Div {
    v_flex().gap_2().child(
        div()
            .text_xs()
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(cx.theme().muted_foreground)
            .child(title),
    )
}

fn fact(name: &'static str, value: String, cx: &App) -> impl IntoElement {
    h_flex()
        .gap_3()
        .items_baseline()
        .text_sm()
        .child(
            div()
                .w(rems(5.75))
                .flex_none()
                .text_color(cx.theme().muted_foreground)
                .child(name),
        )
        .child(div().flex_1().min_w_0().truncate().child(value))
}

impl Render for SettingsDialog {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let state = self.store.read(cx).state().clone();
        let (user, device, homeserver) = match &state.session {
            SessionState::Ready(info) | SessionState::Locked(info) => (
                info.user_id.clone(),
                info.device_id.clone(),
                info.homeserver.clone(),
            ),
            _ => Default::default(),
        };
        let selected = THEMES
            .iter()
            .position(|(preference, _)| *preference == state.settings.values.appearance.theme);
        let saving = matches!(
            state.profile.update,
            ProfileUpdateState::SettingDisplayName { .. }
        );
        let unchanged = self.name.read(cx).value().trim() == self.initial_name;

        // The dialog does not scroll, and zoomed text makes this list tall.
        let room = (window.viewport_size().height - px(150.)).max(px(120.));
        v_flex()
            .id("settings-scroll")
            .w_full()
            .min_w_0()
            .max_h(room)
            .overflow_y_scroll()
            .gap_5()
            .child(
                section("Profile", cx).child(
                    h_flex()
                        .gap_2()
                        .child(div().flex_1().min_w_0().child(Input::new(&self.name)))
                        .child(
                            Button::new("save-name")
                                .label("Save")
                                .disabled(unchanged || saving)
                                .on_click(cx.listener(|this, _, _, cx| this.save_name(cx))),
                        ),
                ),
            )
            .child(
                section("Appearance", cx).child(
                    RadioGroup::new("theme")
                        .children(THEMES.map(|(_, label)| label))
                        .selected_index(selected)
                        .on_change(cx.listener(|this, index: &usize, window, cx| {
                            this.set_theme(THEMES[*index].0.clone(), window, cx)
                        })),
                ),
            )
            .child(
                section("Session", cx)
                    .child(fact("User ID", user, cx))
                    .child(fact("Device ID", device, cx))
                    .child(fact("Homeserver", homeserver, cx)),
            )
            .child(section("Keyboard", cx).child(crate::shortcuts::keyboard_list(cx)))
            .child(
                h_flex().justify_end().child(
                    Button::new("sign-out")
                        .danger()
                        .label("Sign out…")
                        .on_click(cx.listener(|this, _, window, cx| {
                            confirm_sign_out(this.store.clone(), window, cx)
                        })),
                ),
            )
    }
}
