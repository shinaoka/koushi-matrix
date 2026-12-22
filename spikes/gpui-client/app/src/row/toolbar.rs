//! The actions that appear at a row's top right while the pointer is on it.

use gpui_kit::{
    component::{
        ActiveTheme as _, IconName, Sizable as _, WindowExt as _,
        button::{Button, ButtonVariant, ButtonVariants as _},
        h_flex,
        menu::{DropdownMenu as _, PopupMenuItem},
        popover::{Popover, PopoverState},
    },
    *,
};
use koushi_gpui_bridge::protocol::{TimelineCommand, TimelineItem, TimelineItemId};

use super::{Env, RowEvent, RowUi};

const QUICK: [&str; 3] = ["👍", "❤️", "🎉"];
const MORE: [&str; 24] = [
    "😀", "😂", "🙂", "😍", "😮", "😢", "😡", "🤔", "👏", "🙏", "🔥", "✅", "❌", "👀", "💯", "🚀",
    "👎", "💡", "🎊", "😅", "🤝", "💪", "😴", "🥳",
];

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
                    .tooltip(format!("React with {emoji}"))
                    .on_click(move |_, _, cx| env.toggle_reaction(&item, emoji, cx)),
            );
        }
        let (more_ui, change_ui) = (ui.clone(), ui.clone());
        let open = ui.read(cx).more_open;
        let picks = {
            let (env, item, ui) = (env.clone(), item.clone(), ui.clone());
            move |_: &mut PopoverState, _: &mut Window, _: &mut Context<PopoverState>| {
                let mut grid = h_flex().w(px(224.)).flex_wrap().gap_0p5().p_1();
                for emoji in MORE {
                    let (env, item, ui) = (env.clone(), item.clone(), ui.clone());
                    grid = grid.child(
                        Button::new(SharedString::from(format!("more:{emoji}")))
                            .ghost()
                            .small()
                            .label(emoji)
                            .on_click(move |_, _, cx| {
                                env.toggle_reaction(&item, emoji, cx);
                                ui.update(cx, |ui, cx| {
                                    ui.more_open = false;
                                    cx.notify();
                                });
                            }),
                    );
                }
                grid
            }
        };
        let _ = more_ui;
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
                        .tooltip("More reactions"),
                )
                .content(picks),
        );
    }
    if item.actions.can_reply {
        let (view, item) = (env.view.clone(), item.clone());
        bar = bar.child(
            button("reply")
                .icon(IconName::Undo2)
                .tooltip("Reply")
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
                .tooltip("Reply in thread")
                .on_click(move |_, _, cx| {
                    let root_event_id = root.clone();
                    view.update(cx, |_, cx| cx.emit(RowEvent::OpenThread { root_event_id }));
                }),
        );
    }

    let (can_copy, can_edit, can_redact) = (
        item.actions.can_copy && item.body.is_some(),
        item.can_edit,
        item.can_redact,
    );
    if can_copy || can_edit || can_redact {
        let (menu_ui, env, item, event_id) =
            (ui.clone(), env.clone(), item.clone(), event_id.clone());
        bar = bar.child(
            button("menu")
                .icon(IconName::Ellipsis)
                .tooltip("More actions")
                .dropdown_menu_with_anchor(Anchor::TopRight, move |menu, _, _| {
                    let mut menu = menu.min_w(px(160.));
                    if can_copy {
                        let text = item
                            .formatted
                            .as_ref()
                            .map(|f| f.plain_text.clone())
                            .or_else(|| item.body.clone())
                            .unwrap_or_default();
                        menu = menu.item(
                            PopupMenuItem::new("Copy text")
                                .icon(IconName::Copy)
                                .on_click(move |_, _, cx| {
                                    cx.write_to_clipboard(ClipboardItem::new_string(text.clone()))
                                }),
                        );
                    }
                    if can_edit {
                        let (env, item) = (env.clone(), item.clone());
                        menu =
                            menu.item(PopupMenuItem::new("Edit").icon(IconName::Replace).on_click(
                                move |_, _, cx| {
                                    let item = item.clone();
                                    env.view.update(cx, |_, cx| cx.emit(RowEvent::Edit(item)));
                                },
                            ));
                    }
                    if can_redact {
                        let (env, event_id) = (env.clone(), event_id.clone());
                        menu = menu.separator().item(
                            PopupMenuItem::new("Delete")
                                .icon(IconName::Delete)
                                .danger()
                                .on_click(move |_, window, cx| {
                                    confirm_delete(&env, &event_id, window, cx)
                                }),
                        );
                    }
                    menu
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

fn confirm_delete(env: &Env, event_id: &str, window: &mut Window, cx: &mut App) {
    let (env, event_id) = (env.clone(), event_id.to_owned());
    window.open_alert_dialog(cx, move |alert, _, _| {
        let (env, event_id) = (env.clone(), event_id.clone());
        alert
            .title("Delete message")
            .description("This removes the message for everyone in the room.")
            .confirm()
            .ok_text("Delete")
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
