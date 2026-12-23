//! What the timeline shows, how much history an inactive room keeps, quick
//! reactions and the GIF picker. Core owns the values; this page reads them
//! back each frame.

use gpui_kit::{
    component::{
        Disableable as _, IconName, Sizable as _,
        button::{Button, ButtonVariants as _},
        h_flex,
        input::{Input, InputState},
        popover::Popover,
        v_flex,
    },
    prelude::FluentBuilder as _,
    *,
};
use koushi_gpui_bridge::state::{
    DisplaySettings, MAX_QUICK_REACTIONS, QuickReactionsSettings, SettingsPatch, SettingsPatchScope,
};

use super::{gif::GifPage, history::RoomHistory, ui};
use crate::{
    emoji_picker::{PickedEmoji, emoji_picker},
    i18n::{t, tf},
    store::Store,
};

const PICKER_SIZES: [Option<[u16; 2]>; 3] = [None, Some([320, 400]), Some([360, 460])];

/// The list after adding `reaction`, or why it cannot be added.
pub(crate) fn with_reaction(list: &[String], reaction: &str) -> Result<Vec<String>, &'static str> {
    let reaction = reaction.trim();
    if reaction.is_empty() {
        return Err("");
    }
    if list.iter().any(|existing| existing == reaction) {
        return Err("settings.quickReactionsDuplicate");
    }
    if list.len() >= MAX_QUICK_REACTIONS {
        return Err("settings.quickReactionsLimitReached");
    }
    let mut next = list.to_vec();
    next.push(reaction.to_owned());
    Ok(next)
}

/// The list with the reaction at `index` moved by `delta`, or `None` at an end.
pub(crate) fn moved(list: &[String], index: usize, delta: isize) -> Option<Vec<String>> {
    let target = index
        .checked_add_signed(delta)
        .filter(|t| *t < list.len())?;
    let mut next = list.to_vec();
    next.swap(index, target);
    Some(next)
}

pub struct PreferencesPage {
    store: Entity<Store>,
    reaction: Entity<InputState>,
    reaction_error: Option<SharedString>,
    picker_open: bool,
    history: Entity<RoomHistory>,
    gif: Entity<GifPage>,
    _subscriptions: Vec<Subscription>,
}

impl PreferencesPage {
    pub fn new(store: Entity<Store>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let reaction = ui::text_input("settings.quickReactionsPlaceholder", window, cx);
        let observe = cx.observe(&store, |_, _, cx| cx.notify());
        let typing = ui::watch_input(
            &reaction,
            window,
            cx,
            |this, _| this.reaction_error = None,
            |this, window, cx| this.add_reaction(window, cx),
        );
        let history = cx.new(|cx| RoomHistory::new(store.clone(), window, cx));
        let gif = cx.new(|cx| GifPage::new(store.clone(), window, cx));
        Self {
            store,
            reaction,
            reaction_error: None,
            picker_open: false,
            history,
            gif,
            _subscriptions: vec![observe, typing],
        }
    }

    fn display(&self, cx: &App) -> DisplaySettings {
        self.store.read(cx).state().settings.values.display.clone()
    }

    fn save_display(&self, display: DisplaySettings, cx: &mut App) {
        ui::update_settings(
            &self.store,
            cx,
            SettingsPatch {
                display: Some(display),
                ..Default::default()
            },
        );
    }

    fn close_to_tray(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let store = self.store.clone();
        ui::switch_card(
            "close-to-tray",
            Some("icons/minus.svg"),
            t("settings.closeToTray"),
            Some(t("settings.closeToTrayDescription")),
            store.read(cx).state().settings.values.window.close_to_tray,
            false,
            move |close_to_tray, _, cx| {
                let mut window = store.read(cx).state().settings.values.window;
                window.close_to_tray = close_to_tray;
                ui::update_settings(
                    &store,
                    cx,
                    SettingsPatch {
                        scope: Some(SettingsPatchScope::App),
                        window: Some(window),
                        ..Default::default()
                    },
                )
            },
            cx,
        )
    }

    fn picker_size(&self, cx: &App) -> impl IntoElement {
        let store = self.store.clone();
        let saved = store
            .read(cx)
            .state()
            .settings
            .values
            .window
            .emoji_picker_size;
        let selected = PICKER_SIZES.iter().position(|preset| *preset == saved);
        v_flex()
            .gap_1()
            .child(ui::field_name(t("settings.emojiPickerSize"), cx))
            .children(saved.filter(|_| selected.is_none()).map(|[width, height]| {
                div()
                    .debug_selector(|| "emoji-picker-size-custom".to_owned())
                    .text_sm()
                    .child(format!("{width} × {height}"))
            }))
            .child(ui::segmented(
                "emoji-picker-size",
                PICKER_SIZES.map(|size| match size {
                    Some([width, height]) => format!("{width} × {height}").into(),
                    None if saved.is_some() => t("settings.emojiPickerSizeReset"),
                    None => t("settings.emojiPickerSizeDefault"),
                }),
                selected,
                move |index, _, cx| {
                    let mut window = store.read(cx).state().settings.values.window;
                    window.emoji_picker_size = PICKER_SIZES[index];
                    ui::update_settings(
                        &store,
                        cx,
                        SettingsPatch {
                            scope: Some(SettingsPatchScope::App),
                            window: Some(window),
                            ..Default::default()
                        },
                    );
                },
                cx,
            ))
    }

    fn save_reactions(&self, reactions: Option<Vec<String>>, cx: &mut App) {
        ui::update_settings(
            &self.store,
            cx,
            SettingsPatch {
                quick_reactions: Some(QuickReactionsSettings { reactions }),
                ..Default::default()
            },
        );
    }

    /// The list the timeline uses: the chosen one, or the default Core derives.
    fn effective_reactions(&self, cx: &App) -> Vec<String> {
        koushi_gpui_bridge::state::resolve_quick_reactions_profile(
            &self.store.read(cx).state().settings.values,
        )
        .reactions
    }

    fn add_reaction(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let text = self.reaction.read(cx).value().to_string();
        if self.add_text(&text, cx) {
            self.reaction
                .update(cx, |input, cx| input.set_value("", window, cx));
        }
    }

    /// Adds `text`; whether it was added.
    fn add_text(&mut self, text: &str, cx: &mut Context<Self>) -> bool {
        let current = self.effective_reactions(cx);
        let mut added = false;
        match with_reaction(&current, text) {
            Ok(next) => {
                self.save_reactions(Some(next), cx);
                self.reaction_error = None;
                added = true;
            }
            Err("") => {}
            Err(id) => {
                let text = if id == "settings.quickReactionsLimitReached" {
                    tf(id, &[("max", &MAX_QUICK_REACTIONS.to_string())])
                } else {
                    t(id)
                };
                self.reaction_error = Some(text);
            }
        }
        cx.notify();
        added
    }
}

impl Render for PreferencesPage {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let values = self.store.read(cx).state().settings.values.clone();
        let display = values.display;
        let custom = values.quick_reactions.reactions.is_some();
        let list = self.effective_reactions(cx);
        let at_limit = list.len() >= MAX_QUICK_REACTIONS;

        let toggle = |id: &'static str,
                      icon: &'static str,
                      label: &'static str,
                      description: Option<&'static str>,
                      checked: bool,
                      change: fn(&mut DisplaySettings, bool),
                      cx: &mut Context<Self>| {
            let this = cx.entity();
            ui::switch_card(
                id,
                Some(icon),
                t(label),
                description.map(t),
                checked,
                false,
                move |value, _, cx| {
                    this.update(cx, |this, cx| {
                        let mut next = this.display(cx);
                        change(&mut next, value);
                        this.save_display(next, cx);
                    })
                },
                cx,
            )
        };
        let last = list.len().saturating_sub(1);
        let rows = list
            .iter()
            .enumerate()
            .map(|(index, reaction)| {
                let name = |id: &str| tf(id, &[("reaction", reaction)]);
                let step = |id: &'static str,
                            icon: IconName,
                            delta: isize,
                            off: bool,
                            label: SharedString,
                            cx: &mut Context<Self>| {
                    Button::new((id, index))
                        .ghost()
                        .small()
                        .icon(icon)
                        .disabled(off)
                        .accessibility_label(label.clone())
                        .tooltip(label)
                        .on_click(cx.listener(move |this, _, _, cx| {
                            let current = this.effective_reactions(cx);
                            if let Some(next) = moved(&current, index, delta) {
                                this.save_reactions(Some(next), cx);
                            }
                        }))
                };
                let remove_label = name("settings.quickReactionsRemove");
                h_flex()
                    .id(("quick-reaction", index))
                    .w_full()
                    .gap_1()
                    .items_center()
                    .child(div().flex_1().min_w_0().truncate().child(reaction.clone()))
                    .child(step(
                        "quick-reaction-up",
                        IconName::ArrowUp,
                        -1,
                        index == 0,
                        name("settings.quickReactionsMoveUp"),
                        cx,
                    ))
                    .child(step(
                        "quick-reaction-down",
                        IconName::ArrowDown,
                        1,
                        index == last,
                        name("settings.quickReactionsMoveDown"),
                        cx,
                    ))
                    .child(
                        Button::new(("quick-reaction-remove", index))
                            .ghost()
                            .small()
                            .icon(IconName::Delete)
                            .accessibility_label(remove_label.clone())
                            .tooltip(remove_label)
                            .on_click(cx.listener(move |this, _, _, cx| {
                                let mut next = this.effective_reactions(cx);
                                if index < next.len() {
                                    next.remove(index);
                                }
                                this.save_reactions(Some(next), cx);
                            })),
                    )
            })
            .collect::<Vec<_>>();
        let this = cx.entity();
        let pick_store = self.store.clone();
        let picker_open = self.picker_open;

        v_flex()
            .gap_5()
            .child(
                ui::section(t("settings.display"), cx)
                    .child(toggle(
                        "code-wrap",
                        "icons/code-xml.svg",
                        "settings.codeBlockWrap",
                        None,
                        display.code_block_wrap,
                        |d, v| d.code_block_wrap = v,
                        cx,
                    ))
                    .child(toggle(
                        "hide-redacted",
                        "icons/eye-off.svg",
                        "settings.hideRedacted",
                        None,
                        display.hide_redacted,
                        |d, v| d.hide_redacted = v,
                        cx,
                    ))
                    // macOS always keeps the app in the Dock.
                    .when(cfg!(not(target_os = "macos")), |this| {
                        this.child(self.close_to_tray(cx))
                    })
                    .child(self.picker_size(cx)),
            )
            .child(ui::section(t("settings.timeline"), cx).child(toggle(
                "show-room-changes",
                "icons/users.svg",
                "settings.showRoomAndMemberChanges",
                Some("settings.showRoomAndMemberChangesDescription"),
                display.show_room_and_member_changes,
                |d, v| d.show_room_and_member_changes = v,
                cx,
            )))
            .child(self.history.clone())
            .child(
                ui::section(t("settings.quickReactions"), cx)
                    .child(crate::ui::muted(
                        t("settings.quickReactionsDescription"),
                        cx,
                    ))
                    .child(crate::ui::muted(
                        t(if custom {
                            "settings.quickReactionsStatusCustom"
                        } else {
                            "settings.quickReactionsStatusDefault"
                        }),
                        cx,
                    ))
                    .when(custom && list.is_empty(), |this| {
                        this.child(crate::ui::muted(t("settings.quickReactionsEmpty"), cx))
                    })
                    .child(v_flex().gap_1().children(rows))
                    .child(
                        h_flex()
                            .gap_2()
                            .child(div().flex_1().min_w_0().child(Input::new(&self.reaction)))
                            .child({
                                let (open_view, pick_view) = (this.clone(), this.clone());
                                Popover::new("quick-reaction-picker")
                                    .open(picker_open)
                                    .on_open_change(move |open, _, cx| {
                                        let open = *open;
                                        open_view.update(cx, |this, cx| {
                                            this.picker_open = open;
                                            cx.notify();
                                        });
                                    })
                                    .trigger(
                                        Button::new("pick-reaction")
                                            .ghost()
                                            .small()
                                            .icon(IconName::Plus)
                                            .disabled(at_limit)
                                            .accessibility_label(t(
                                                "settings.quickReactionsPickEmoji",
                                            ))
                                            .tooltip(t("settings.quickReactionsPickEmoji")),
                                    )
                                    .content(move |_, _, _| {
                                        let pick_view = pick_view.clone();
                                        emoji_picker(
                                            "quick-reaction-emoji",
                                            pick_store.clone(),
                                            move |picked, _, cx| {
                                                let key = match picked {
                                                    PickedEmoji::Unicode(text) => text,
                                                    PickedEmoji::Custom { mxc_uri, .. } => mxc_uri,
                                                };
                                                pick_view.update(cx, |this, cx| {
                                                    this.add_text(&key, cx);
                                                    this.picker_open = false;
                                                    cx.notify();
                                                });
                                            },
                                        )
                                    })
                            })
                            .child(
                                Button::new("add-reaction")
                                    .small()
                                    .label(t("settings.quickReactionsAdd"))
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.add_reaction(window, cx)
                                    })),
                            ),
                    )
                    .when_some(self.reaction_error.clone(), |this, text| {
                        this.child(crate::ui::problem(text, cx))
                    })
                    .when(custom, |this| {
                        this.child(
                            h_flex().child(
                                Button::new("reset-reactions")
                                    .ghost()
                                    .small()
                                    .label(t("settings.quickReactionsReset"))
                                    .on_click(
                                        cx.listener(|this, _, _, cx| this.save_reactions(None, cx)),
                                    ),
                            ),
                        )
                    }),
            )
            .child(self.gif.clone())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[core::prelude::v1::test]
    fn a_reaction_moves_one_place_and_stops_at_the_ends() {
        let list: Vec<String> = ["a", "b", "c"].map(String::from).to_vec();
        assert_eq!(moved(&list, 1, -1).unwrap(), ["b", "a", "c"]);
        assert_eq!(moved(&list, 1, 1).unwrap(), ["a", "c", "b"]);
        assert!(moved(&list, 0, -1).is_none());
        assert!(moved(&list, 2, 1).is_none());
    }

    #[core::prelude::v1::test]
    fn a_reaction_is_added_once_and_up_to_the_limit() {
        let list = vec!["👍".to_owned()];
        assert_eq!(with_reaction(&list, " 🎉 ").unwrap(), ["👍", "🎉"]);
        assert_eq!(
            with_reaction(&list, "👍"),
            Err("settings.quickReactionsDuplicate")
        );
        assert_eq!(with_reaction(&list, "  "), Err(""));
        let full: Vec<String> = (0..MAX_QUICK_REACTIONS).map(|n| n.to_string()).collect();
        assert_eq!(
            with_reaction(&full, "x"),
            Err("settings.quickReactionsLimitReached")
        );
    }
}
