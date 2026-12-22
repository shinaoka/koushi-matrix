//! The actions that appear at a row's top right while the pointer is on it.

use gpui_kit::{
    component::{
        ActiveTheme as _, IconName, Sizable as _, WindowExt as _,
        button::{Button, ButtonVariant, ButtonVariants as _},
        h_flex,
        menu::{DropdownMenu as _, PopupMenu, PopupMenuItem},
        popover::{Popover, PopoverState},
    },
    *,
};
use koushi_gpui_bridge::protocol::{TimelineCommand, TimelineItem, TimelineItemId};

use super::{
    Env, RowEvent, RowUi,
    actions::{self, icon},
};
use crate::{
    emoji_picker::{PickedEmoji, emoji_picker},
    i18n::{t, tf},
};

const QUICK: [&str; 3] = ["👍", "❤️", "🎉"];

pub fn render(
    item: &TimelineItem,
    id: &str,
    in_thread: bool,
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
    let mut bar = h_flex()
        .absolute()
        .top(px(-2.))
        .right(px(12.))
        .gap_0p5()
        .p_0p5()
        .rounded_md()
        .border_1()
        .border_color(theme.border)
        .bg(theme.background)
        .shadow_sm();

    if item.can_react {
        for emoji in QUICK {
            let (env, item) = (env.clone(), item.clone());
            bar = bar.child(
                button(&format!("react:{emoji}"))
                    .label(emoji)
                    .tooltip(tf("timeline.reactionOption", &[("emoji", emoji)]))
                    .on_click(move |_, _, cx| env.toggle_reaction(&item, emoji, cx)),
            );
        }
        let change_ui = ui.clone();
        let open = ui.read(cx).more_open;
        let picks = {
            let (env, item, ui, id) = (env.clone(), item.clone(), ui.clone(), id.to_owned());
            move |_: &mut PopoverState, _: &mut Window, cx: &mut Context<PopoverState>| {
                let popover = cx.entity();
                let (env, item, ui) = (env.clone(), item.clone(), ui.clone());
                emoji_picker(
                    SharedString::from(format!("{id}:picker")),
                    env.store.clone(),
                    move |picked, window, cx| {
                        let key = match picked {
                            PickedEmoji::Unicode(text) => text,
                            // A custom emoji reacts with its content URI.
                            PickedEmoji::Custom { mxc_uri, .. } => mxc_uri,
                        };
                        env.toggle_reaction(&item, &key, cx);
                        ui.update(cx, |ui, cx| {
                            ui.more_open = false;
                            cx.notify();
                        });
                        popover.update(cx, |state, cx| state.dismiss(window, cx));
                    },
                )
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
                        .icon(IconName::Plus)
                        .tooltip(t("timeline.moreReactions")),
                )
                .content(picks),
        );
    }
    if item.actions.can_reply {
        let (view, item) = (env.view.clone(), item.clone());
        bar = bar.child(
            button("reply")
                .icon(IconName::Undo2)
                .tooltip(t("timeline.replyToMessage"))
                .on_click(move |_, _, cx| {
                    let item = item.clone();
                    view.update(cx, |_, cx| cx.emit(RowEvent::Reply(item)));
                }),
        );
    }
    if !in_thread {
        let (view, root) = (
            env.view.clone(),
            item.thread_root.clone().unwrap_or_else(|| event_id.clone()),
        );
        bar = bar.child(
            button("thread")
                .icon(IconName::GalleryVerticalEnd)
                .tooltip(t("timeline.replyInThread"))
                .on_click(move |_, _, cx| {
                    let root_event_id = root.clone();
                    view.update(cx, |_, cx| cx.emit(RowEvent::OpenThread { root_event_id }));
                }),
        );
    }

    // Whether there is a menu at all is decided now; what is in it, when it opens.
    if !actions::plan(item, &env.room_id(), env.store.read(cx).state()).is_empty() {
        let (menu_ui, env, item, event_id) =
            (ui.clone(), env.clone(), item.clone(), event_id.clone());
        bar = bar.child(
            button("menu")
                .icon(IconName::Ellipsis)
                .tooltip(t("timeline.messageActions"))
                .dropdown_menu_with_anchor(Anchor::TopRight, move |menu, _, cx| {
                    let plan = actions::plan(&item, &env.room_id(), env.store.read(cx).state());
                    build_menu(menu, plan, &env, &item, &event_id)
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
    bar.into_any_element()
}

fn build_menu(
    mut menu: PopupMenu,
    plan: actions::MenuPlan,
    env: &Env,
    item: &TimelineItem,
    event_id: &str,
) -> PopupMenu {
    menu = menu.min_w(px(180.));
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

fn confirm_delete(env: &Env, event_id: &str, window: &mut Window, cx: &mut App) {
    let (env, event_id) = (env.clone(), event_id.to_owned());
    window.open_alert_dialog(cx, move |alert, _, _| {
        let (env, event_id) = (env.clone(), event_id.clone());
        alert
            .title(t("timeline.redactMessage"))
            // No catalogue text for this sentence.
            .description("This removes the message for everyone in the room.")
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
