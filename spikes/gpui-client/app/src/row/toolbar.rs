//! The actions that appear at a row's top right while the pointer is on it.

use gpui_kit::{
    component::{
        ActiveTheme as _, IconName, Sizable as _, WindowExt as _,
        button::{Button, ButtonVariant, ButtonVariants as _},
        h_flex,
        menu::{DropdownMenu as _, PopupMenu, PopupMenuItem},
        popover::{Popover, PopoverState},
        v_flex,
    },
    *,
};
use koushi_gpui_bridge::protocol::{TimelineCommand, TimelineItem, TimelineItemId};

use super::{
    Env, RowEvent, RowUi,
    actions::{self, icon},
};
use crate::{
    emoji_picker::{PickedEmoji, emoji_picker_anchored},
    i18n::{t, tf},
};

/// The entries of the "…" menu: what the bar does not offer as a button.
fn menu_plan(item: &TimelineItem, env: &Env, cx: &App) -> actions::MenuPlan {
    let mut plan = actions::plan(item, &env.room_id(), env.store.read(cx).state());
    plan.edit = false;
    plan.pin = None;
    plan.delete = false;
    plan
}

/// Where the row's hover action bar sits.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Placement {
    /// Default and comfortable rows: floats at the top right of the row, half
    /// above it.
    RowTopRight,
    /// Compact rows: stays in the upper right but inside the row, so it never
    /// overhangs the row above's lower corners.
    CompactTopRight,
    /// Notice lines have no floating bar: their few controls sit inline.
    InlineNotice,
}

pub fn render(
    item: &TimelineItem,
    id: &str,
    in_thread: bool,
    placement: Placement,
    ui: &Entity<RowUi>,
    env: &Env,
    cx: &App,
) -> AnyElement {
    let theme = cx.theme();
    let TimelineItemId::Event { event_id } = &item.id else {
        return Empty.into_any_element();
    };
    let button = |suffix: &str| {
        Button::new(SharedString::from(format!("{id}:{suffix}")))
            .ghost()
            .xsmall()
    };
    let notice = placement == Placement::InlineNotice;
    // The shipped bar: top right of the row. A notice line has no bar: its few
    // controls sit after the sentence.
    let mut bar = match placement {
        Placement::InlineNotice => h_flex().gap(px(2.)).ml(px(8.)).self_center(),
        Placement::RowTopRight => h_flex()
            .debug_selector(|| "row-toolbar".to_owned())
            .absolute()
            .top(px(-10.))
            .right(px(8.))
            .gap(px(2.))
            .p(px(2.))
            .rounded(px(6.))
            .border_1()
            .border_color(theme.border)
            .bg(theme.background)
            .shadow_sm()
            .occlude(),
        Placement::CompactTopRight => h_flex()
            .debug_selector(|| "row-toolbar".to_owned())
            .absolute()
            .top(px(0.))
            .right(px(8.))
            .gap(px(2.))
            .p(px(2.))
            .rounded(px(6.))
            .border_1()
            .border_color(theme.border)
            .bg(theme.background)
            .shadow_sm()
            .occlude(),
    };
    let full = actions::plan(item, &env.room_id(), env.store.read(cx).state());

    if item.can_react {
        let quick = koushi_gpui_bridge::state::resolve_quick_reactions_profile(
            &env.store.read(cx).state().settings.values,
        )
        .reactions;
        let change_ui = ui.clone();
        let open = ui.read(cx).more_open;
        let picks = {
            let (env, item, ui, id) = (env.clone(), item.clone(), ui.clone(), id.to_owned());
            move |_: &mut PopoverState, _: &mut Window, cx: &mut Context<PopoverState>| {
                let popover = cx.entity();
                let react = {
                    let (env, item, ui, popover) =
                        (env.clone(), item.clone(), ui.clone(), popover.clone());
                    move |key: String, window: &mut Window, cx: &mut App| {
                        env.toggle_reaction(&item, &key, cx);
                        ui.update(cx, |ui, cx| {
                            ui.more_open = false;
                            cx.notify();
                        });
                        popover.update(cx, |state, cx| state.dismiss(window, cx));
                    }
                };
                let quick_row =
                    h_flex()
                        .gap(px(2.))
                        .p(px(4.))
                        .children(quick.iter().map(|emoji| {
                            let (emoji, react) = (emoji.clone(), react.clone());
                            Button::new(SharedString::from(format!("{id}:quick:{emoji}")))
                                .ghost()
                                .xsmall()
                                .label(emoji.clone())
                                .tooltip(tf("timeline.reactionOption", &[("emoji", &emoji)]))
                                .on_click(move |_, window, cx| react(emoji.clone(), window, cx))
                        }));
                let picker = emoji_picker_anchored(
                    SharedString::from(format!("{id}:picker")),
                    env.store.clone(),
                    Anchor::TopRight,
                    move |picked, window, cx| {
                        let key = match picked {
                            PickedEmoji::Unicode(text) => text,
                            // A custom emoji reacts with its content URI.
                            PickedEmoji::Custom { mxc_uri, .. } => mxc_uri,
                        };
                        react(key, window, cx);
                    },
                );
                v_flex().child(quick_row).child(picker)
            }
        };
        bar = bar.child(
            Popover::new(SharedString::from(format!("{id}:more")))
                .anchor(Anchor::TopRight)
                .open(open)
                .on_open_change(move |open, _, cx| {
                    let open = *open;
                    change_ui.update(cx, |ui, cx| {
                        ui.more_open = open;
                        cx.notify();
                    });
                })
                .trigger(
                    button("more")
                        .icon(icon("face-slightly-smiling-plus"))
                        .tooltip(t("timeline.addReaction")),
                )
                .content(picks),
        );
    }
    if item.actions.can_reply && !notice {
        let (view, item) = (env.view.clone(), item.clone());
        bar = bar.child(
            button("reply")
                .icon(icon("reply"))
                .tooltip(t("timeline.replyToMessage"))
                .on_click(move |_, _, cx| {
                    let item = item.clone();
                    view.update(cx, |_, cx| cx.emit(RowEvent::Reply(item)));
                }),
        );
    }
    if !in_thread && !notice {
        let (view, root) = (
            env.view.clone(),
            item.thread_root.clone().unwrap_or_else(|| event_id.clone()),
        );
        bar = bar.child(
            button("thread")
                .icon(icon("message-circle"))
                .tooltip(t("timeline.replyInThread"))
                .on_click(move |_, _, cx| {
                    let root_event_id = root.clone();
                    view.update(cx, |_, cx| cx.emit(RowEvent::OpenThread { root_event_id }));
                }),
        );
    }
    if full.edit && !notice {
        let (view, item) = (env.view.clone(), item.clone());
        bar = bar.child(
            button("edit")
                .icon(icon("pen-line"))
                .tooltip(t("timeline.editMessage"))
                .on_click(move |_, _, cx| {
                    let item = item.clone();
                    view.update(cx, |_, cx| cx.emit(RowEvent::Edit(item)));
                }),
        );
    }
    if let Some(pinned) = full.pin {
        let (env, event_id) = (env.clone(), event_id.clone());
        bar = bar.child(
            button("pin")
                .icon(icon(if pinned { "pin-off" } else { "pin" }))
                .tooltip(t(if pinned {
                    "timeline.unpinMessage"
                } else {
                    "timeline.pinMessage"
                }))
                .on_click(move |_, _, cx| env.toggle_pin(&event_id, pinned, cx)),
        );
    }

    // Whether there is a menu at all is decided now; what is in it, when it opens.
    if !menu_plan(item, env, cx).is_empty() {
        let (menu_ui, env, item, event_id) =
            (ui.clone(), env.clone(), item.clone(), event_id.clone());
        bar = bar.child(
            button("menu")
                .debug_selector(|| "toolbar-menu".to_owned())
                .icon(IconName::Ellipsis)
                .tooltip(t("timeline.messageActions"))
                .dropdown_menu_with_anchor(Anchor::TopRight, move |menu, window, cx| {
                    let plan = menu_plan(&item, &env, cx);
                    // The window's selection: the bar keeps it while it is used.
                    let selected = Some(gpui_kit::base::TextSelection::selected_text(window, cx))
                        .filter(|text| !text.trim().is_empty());
                    build_menu(menu, plan, selected, &env, &item, &event_id)
                })
                .on_open_change(move |open, _, cx| {
                    let open = *open;
                    menu_ui.update(cx, |ui, cx| {
                        ui.menu_open = open;
                        cx.notify();
                    });
                }),
        );
    }
    if full.delete && !notice {
        let (env, event_id) = (env.clone(), event_id.clone());
        bar = bar.child(
            button("delete")
                .icon(icon("trash"))
                .tooltip(t("timeline.redactMessage"))
                .on_click(move |_, window, cx| confirm_delete(&env, &event_id, window, cx)),
        );
    }
    let keep_id = SharedString::from(format!("{id}:keep"));
    if notice {
        return gpui_kit::base::ElementExt::keep_text_selection(bar, keep_id).into_any_element();
    }
    let hover_ui = ui.clone();
    let floating = gpui_kit::base::ElementExt::keep_text_selection(
        bar.id(SharedString::from(format!("{id}:toolbar")))
            .on_hover(move |hovered, _, cx| {
                hover_ui.update(cx, |ui, cx| {
                    if ui.toolbar_hovered != *hovered {
                        ui.toolbar_hovered = *hovered;
                        cx.notify();
                    }
                });
            }),
        keep_id,
    );
    floating.into_any_element()
}

pub(crate) fn build_menu(
    mut menu: PopupMenu,
    plan: actions::MenuPlan,
    selected: Option<String>,
    env: &Env,
    item: &TimelineItem,
    event_id: &str,
) -> PopupMenu {
    menu = menu.min_w(px(180.));
    if let Some(text) = selected {
        let copy = text.clone();
        menu = menu.item(
            PopupMenuItem::new(t("context.copySelectedText"))
                .icon(icon("copy"))
                .on_click(move |_, _, cx| {
                    cx.write_to_clipboard(ClipboardItem::new_string(copy.clone()))
                }),
        );
        if let Some(url) = web_search_url(&text) {
            menu = menu.item(
                PopupMenuItem::new(t("context.searchWebForSelectedText"))
                    .icon(IconName::Search)
                    .on_click(move |_, _, cx| cx.open_url(&url)),
            );
        }
        menu = menu.separator();
    }
    if let Some(target) = plan.sender_alias {
        let store = env.store.clone();
        menu = menu.item(
            PopupMenuItem::new(target.menu_label())
                .icon(icon("pen-line"))
                .on_click(move |_, window, cx| {
                    actions::open_alias(store.clone(), target.clone(), window, cx)
                }),
        );
    }
    if plan.copy_image {
        let (env, event_id) = (env.clone(), event_id.to_owned());
        let mimetype = item.media.as_ref().and_then(|media| media.mimetype.clone());
        menu = menu.item(
            PopupMenuItem::new(t("timeline.copyImage"))
                .icon(icon("image"))
                .on_click(move |_, _, cx| {
                    let (room_id, event_id) = (env.room_id(), event_id.clone());
                    let mimetype = mimetype.clone();
                    env.media.update(cx, |media, cx| {
                        media.copy_image(&room_id, &event_id, mimetype.as_deref(), cx)
                    });
                }),
        );
    }
    if let Some(text) = plan.copy_text {
        menu = menu.item(
            PopupMenuItem::new(t("timeline.copyMessage"))
                .icon(icon("copy"))
                .on_click(move |_, _, cx| {
                    cx.write_to_clipboard(ClipboardItem::new_string(text.clone()))
                }),
        );
    }
    if let Some(link) = plan.copy_link {
        menu = menu.item(
            PopupMenuItem::new(t("timeline.copyPermalink"))
                .icon(icon("link"))
                .on_click(move |_, _, cx| {
                    cx.write_to_clipboard(ClipboardItem::new_string(link.clone()))
                }),
        );
    }
    if plan.forward {
        let (env, event_id) = (env.clone(), event_id.to_owned());
        menu = menu.item(
            PopupMenuItem::new(t("timeline.forwardMessage"))
                .icon(icon("forward"))
                .on_click(move |_, window, cx| actions::open_forward(&env, &event_id, window, cx)),
        );
    }
    if let Some(pinned) = plan.pin {
        let (env, event_id) = (env.clone(), event_id.to_owned());
        menu = menu.item(
            PopupMenuItem::new(t(if pinned {
                "timeline.unpinMessage"
            } else {
                "timeline.pinMessage"
            }))
            .icon(icon(if pinned { "pin-off" } else { "pin" }))
            .on_click(move |_, _, cx| env.toggle_pin(&event_id, pinned, cx)),
        );
    }
    if let Some(saved) = plan.save {
        let (env, event_id) = (env.clone(), event_id.to_owned());
        menu = menu.item(
            PopupMenuItem::new(t(if saved {
                "savedMessages.unsaveAction"
            } else {
                "savedMessages.saveAction"
            }))
            .icon(icon(if saved { "bookmark-minus" } else { "bookmark" }))
            .on_click(move |_, _, cx| env.toggle_saved(&event_id, saved, cx)),
        );
    }
    if plan.request_keys {
        let (env, event_id) = (env.clone(), event_id.to_owned());
        menu = menu.item(
            PopupMenuItem::new(t("timeline.requestRoomKey"))
                .icon(icon("key-round"))
                .on_click(move |_, _, cx| env.request_keys(&event_id, cx)),
        );
    }
    if plan.edit {
        let (env, item) = (env.clone(), item.clone());
        menu = menu.item(
            PopupMenuItem::new(t("timeline.editMessage"))
                .icon(IconName::Replace)
                .on_click(move |_, _, cx| {
                    let item = item.clone();
                    env.view.update(cx, |_, cx| cx.emit(RowEvent::Edit(item)));
                }),
        );
    }
    if plan.view_source {
        let (env, event_id) = (env.clone(), event_id.to_owned());
        menu = menu.item(
            PopupMenuItem::new(t("timeline.viewSource"))
                .icon(icon("code"))
                .on_click(move |_, window, cx| actions::open_source(&env, &event_id, window, cx)),
        );
    }
    if plan.report || plan.delete {
        menu = menu.separator();
    }
    if plan.report {
        let (env, event_id) = (env.clone(), event_id.to_owned());
        menu = menu.item(
            PopupMenuItem::new(t("action.report"))
                .icon(icon("flag"))
                .danger()
                .on_click(move |_, window, cx| actions::open_report(&env, &event_id, window, cx)),
        );
    }
    if plan.delete {
        let (env, event_id) = (env.clone(), event_id.to_owned());
        menu = menu.item(
            PopupMenuItem::new(t("timeline.redactMessage"))
                .icon(IconName::Delete)
                .danger()
                .on_click(move |_, window, cx| confirm_delete(&env, &event_id, window, cx)),
        );
    }
    menu
}

/// The fixed search provider, with the trimmed selection as the one query.
fn web_search_url(text: &str) -> Option<String> {
    let text = text.trim();
    if text.is_empty() {
        return None;
    }
    let mut url = String::from("https://duckduckgo.com/?q=");
    for byte in text.bytes() {
        if byte.is_ascii_alphanumeric() || b"-_.~".contains(&byte) {
            url.push(byte as char);
        } else {
            url.push_str(&format!("%{byte:02X}"));
        }
    }
    Some(url)
}

pub(crate) fn confirm_delete(env: &Env, event_id: &str, window: &mut Window, cx: &mut App) {
    let (env, event_id) = (env.clone(), event_id.to_owned());
    window.open_alert_dialog(cx, move |alert, _, _| {
        let (env, event_id) = (env.clone(), event_id.clone());
        alert
            .title(t("timeline.redactMessage"))
            .description(t("timeline.redactMessageConfirm"))
            .confirm()
            .ok_text(t("timeline.redactMessage"))
            .ok_variant(ButtonVariant::Danger)
            .on_ok(move |_, _, cx| {
                let (key, event_id) = (env.key.clone(), event_id.clone());
                env.command("delete the message", cx, move |request_id| {
                    TimelineCommand::Redact {
                        request_id,
                        key,
                        event_id,
                    }
                });
                true
            })
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::prelude::v1::test;

    #[test]
    fn the_selection_is_one_encoded_query() {
        assert_eq!(
            web_search_url(" a b&c é ").as_deref(),
            Some("https://duckduckgo.com/?q=a%20b%26c%20%C3%A9")
        );
        assert_eq!(web_search_url("  \n "), None);
    }

    #[test]
    fn delete_confirmation_text_is_in_every_catalogue() {
        crate::i18n::assert_in_every_catalogue("timeline.redactMessage");
        crate::i18n::assert_in_every_catalogue("timeline.redactMessageConfirm");
    }

    #[test]
    fn copy_image_text_is_in_every_catalogue() {
        crate::i18n::assert_in_every_catalogue("timeline.copyImage");
    }
}
