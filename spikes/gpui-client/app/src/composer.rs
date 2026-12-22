//! The message composer of one timeline.

use gpui_kit::{
    component::{
        ActiveTheme as _, IconName,
        button::{Button, ButtonVariants as _},
        h_flex,
        input::{InputEvent, Textarea, TextareaState},
        v_flex,
    },
    *,
};
use koushi_gpui_bridge::{
    protocol::{TimelineItem, TimelineItemId, TimelineKey},
    state::ComposerDocument,
};

use crate::store::Store;

pub enum ComposerMode {
    Message,
    Reply(TimelineItem),
    Edit(TimelineItem),
}

pub struct Composer {
    store: Entity<Store>,
    key: TimelineKey,
    input: Entity<TextareaState>,
    mode: ComposerMode,
    _subscription: Subscription,
}

impl Composer {
    pub fn new(
        store: Entity<Store>,
        key: TimelineKey,
        placeholder: SharedString,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let input = cx.new(|cx| {
            TextareaState::new(window, cx)
                .auto_grow(1, 8)
                .submit_on_enter(true)
                .placeholder(placeholder)
        });
        let subscription = cx.subscribe_in(&input, window, |this, input, event, window, cx| {
            // Enter that confirms an IME candidate must never send.
            if matches!(event, InputEvent::PressEnter { shift: false, .. })
                && !input.update(cx, |input, _| input.is_composing())
            {
                this.submit(window, cx);
            }
        });
        Self {
            store,
            key,
            input,
            mode: ComposerMode::Message,
            _subscription: subscription,
        }
    }

    pub fn focus(&self, window: &mut Window, cx: &mut Context<Self>) {
        self.input.update(cx, |input, cx| input.focus(window, cx));
    }

    pub fn reply_to(&mut self, item: TimelineItem, window: &mut Window, cx: &mut Context<Self>) {
        self.mode = ComposerMode::Reply(item);
        self.focus(window, cx);
        cx.notify();
    }

    pub fn edit(&mut self, item: TimelineItem, window: &mut Window, cx: &mut Context<Self>) {
        let body = item.body.clone().unwrap_or_default();
        self.input
            .update(cx, |input, cx| input.set_value(body, window, cx));
        self.mode = ComposerMode::Edit(item);
        self.focus(window, cx);
        cx.notify();
    }

    fn submit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let text = self.input.read(cx).value().trim().to_owned();
        if text.is_empty() {
            return;
        }
        let document = ComposerDocument::from_plain_text(text);
        let in_reply_to = match &self.mode {
            ComposerMode::Reply(TimelineItem {
                id: TimelineItemId::Event { event_id },
                ..
            }) => Some(event_id.clone()),
            _ => None,
        };
        let key = self.key.clone();
        self.store.update(cx, |store, _| {
            let request = store.bridge().send_message(key, document, in_reply_to);
            store.watch(request, "send the message");
        });
        self.mode = ComposerMode::Message;
        self.input
            .update(cx, |input, cx| input.set_value("", window, cx));
        cx.notify();
    }
}

impl Render for Composer {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        v_flex()
            .w_full()
            .flex_none()
            .p_3()
            .border_t_1()
            .border_color(cx.theme().border)
            .child(
                h_flex()
                    .items_end()
                    .gap_2()
                    .child(div().flex_1().min_w_0().child(Textarea::new(&self.input)))
                    .child(
                        Button::new("send")
                            .primary()
                            .icon(IconName::ArrowUp)
                            .on_click(cx.listener(|this, _, window, cx| this.submit(window, cx))),
                    ),
            )
    }
}
