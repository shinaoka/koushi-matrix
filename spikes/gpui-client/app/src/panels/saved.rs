//! Saved messages, shown in the right panel (the window gives it the header). Core keeps the list on the homeserver;
//! the view asks for it and shows it.

use gpui_kit::{
    component::{
        ActiveTheme as _, Disableable as _, Icon, Sizable as _,
        button::{Button, ButtonVariants as _},
        h_flex,
        scroll::ScrollableElement as _,
        v_flex,
    },
    *,
};
use koushi_gpui_bridge::{
    protocol::{AccountCommand, SavedMessagesRequest},
    state::{
        EventNavigationSource, SavedMessageItem, SavedMessagesFailureKind, SavedMessagesLoadState,
        SavedMessagesOperation, SavedMessagesOperationState,
    },
};

use super::ui::jump;
use crate::{
    i18n::{t, tf},
    sidebar::dispatch,
    store::Store,
};
use koushi_gpui_bridge::protocol::CoreCommand;

pub struct SavedView {
    store: Entity<Store>,
    _subscriptions: Vec<Subscription>,
}

impl SavedView {
    pub fn new(store: Entity<Store>, _: &mut Window, cx: &mut Context<Self>) -> Self {
        let this = Self {
            store: store.clone(),
            _subscriptions: vec![cx.observe(&store, |_, _, cx| cx.notify())],
        };
        this.refresh(cx);
        this
    }

    fn refresh(&self, cx: &mut App) {
        dispatch(&self.store, cx, "load the saved messages", |request_id| {
            CoreCommand::Account(AccountCommand::SavedMessages {
                request_id,
                request: SavedMessagesRequest::List,
            })
        });
    }

    fn row(&self, item: &SavedMessageItem, label: String, cx: &mut Context<Self>) -> Div {
        let theme = cx.theme().clone();
        let hover = theme.list_hover;
        let (room, event) = (item.room_id.clone(), item.event_id.clone());
        let (unsave_room, unsave_event) = (room.clone(), event.clone());
        let (store, unsave_store) = (self.store.clone(), self.store.clone());
        h_flex()
            .w_full()
            .flex_none()
            .px(px(16.))
            .py_2()
            .gap_2()
            .items_center()
            .border_b_1()
            .border_color(theme.border)
            .child(
                h_flex()
                    .id(SharedString::from(format!("saved-{}", item.event_id)))
                    .test_support()
                    .role(Role::Button)
                    .aria_label(label.clone())
                    .flex_1()
                    .min_w_0()
                    .gap(px(10.))
                    .px(px(6.))
                    .py(px(4.))
                    .items_center()
                    .rounded_md()
                    .cursor_pointer()
                    .hover(move |this| this.bg(hover))
                    .on_click(move |_, window, cx| {
                        jump(
                            &store,
                            room.clone(),
                            event.clone(),
                            EventNavigationSource::Activity,
                            window,
                            cx,
                        )
                    })
                    .child(
                        Icon::empty()
                            .path("icons/bookmark.svg")
                            .size_4()
                            .text_color(theme.muted_foreground),
                    )
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .gap(px(2.))
                            .child(
                                div()
                                    .truncate()
                                    .text_sm()
                                    .font_weight(FontWeight::MEDIUM)
                                    .child(label),
                            )
                            .child(
                                div()
                                    .truncate()
                                    .text_xs()
                                    .text_color(theme.muted_foreground)
                                    .child(tf(
                                        "savedMessages.savedAt",
                                        &[("time", &crate::format::moment(item.ts))],
                                    )),
                            ),
                    )
                    .child(
                        Icon::empty()
                            .path("icons/arrow-up-right.svg")
                            .size_3()
                            .text_color(theme.muted_foreground),
                    ),
            )
            .child(
                Button::new(SharedString::from(format!("unsave-{}", item.event_id)))
                    .ghost()
                    .small()
                    .icon(Icon::empty().path("icons/bookmark-minus.svg"))
                    .tooltip(t("savedMessages.unsaveAction"))
                    .on_click(move |_, _, cx| {
                        let (room_id, event_id) = (unsave_room.clone(), unsave_event.clone());
                        dispatch(
                            &unsave_store,
                            cx,
                            "remove the saved message",
                            |request_id| {
                                CoreCommand::Account(AccountCommand::SavedMessages {
                                    request_id,
                                    request: SavedMessagesRequest::Unsave { room_id, event_id },
                                })
                            },
                        );
                    }),
            )
    }
}

fn failure_text(kind: SavedMessagesFailureKind) -> SharedString {
    t(match kind {
        SavedMessagesFailureKind::NotSaved => "savedMessages.errorNotSaved",
        SavedMessagesFailureKind::Forbidden => "savedMessages.errorForbidden",
        SavedMessagesFailureKind::Network => "savedMessages.errorNetwork",
        _ => "savedMessages.operationFailed",
    })
}

impl Render for SavedView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let state = self.store.read(cx).state().clone();
        let saved = &state.saved_messages;
        let loading = matches!(saved.load, SavedMessagesLoadState::Loading { .. });
        let (muted, danger, line) = (
            cx.theme().muted_foreground,
            cx.theme().danger,
            cx.theme().border,
        );
        let status = |text: SharedString, colour: Hsla| {
            h_flex()
                .w_full()
                .flex_none()
                .px(px(16.))
                .py_2()
                .gap_2()
                .border_b_1()
                .border_color(line)
                .text_xs()
                .text_color(colour)
                .child(div().flex_1().min_w_0().child(text))
        };
        let mut view = v_flex().id("saved-view").size_full().min_w_0().child(
            h_flex()
                .w_full()
                .flex_none()
                .justify_end()
                .px(px(16.))
                .py_2()
                .border_b_1()
                .border_color(line)
                .child(
                    Button::new("saved-refresh")
                        .small()
                        .icon(Icon::empty().path("icons/refresh-cw.svg"))
                        .label(t("savedMessages.refresh"))
                        .tooltip(t("savedMessages.refresh"))
                        .disabled(loading)
                        .on_click(cx.listener(|this, _, _, cx| this.refresh(cx))),
                ),
        );
        if loading && !saved.items.is_empty() {
            view = view.child(status(t("savedMessages.refreshing"), muted));
        }
        if let SavedMessagesOperationState::Working { operation, .. } = &saved.operation {
            view = view.child(status(
                t(match operation {
                    SavedMessagesOperation::Save => "savedMessages.saving",
                    SavedMessagesOperation::Unsave => "savedMessages.unsaving",
                }),
                muted,
            ));
        }
        if matches!(saved.load, SavedMessagesLoadState::Failed { .. }) {
            view = view.child(
                status(t("savedMessages.loadFailed"), danger).child(
                    Button::new("saved-retry")
                        .small()
                        .label(t("savedMessages.retry"))
                        .on_click(cx.listener(|this, _, _, cx| this.refresh(cx))),
                ),
            );
        }
        if let SavedMessagesOperationState::Failed { failure_kind, .. } = &saved.operation {
            view = view.child(status(failure_text(*failure_kind), danger));
        }
        if saved.items.is_empty() {
            return view.child(if loading {
                crate::ui::note(t("savedMessages.loading"), cx)
            } else {
                v_flex()
                    .w_full()
                    .px(px(20.))
                    .py(px(28.))
                    .gap(px(6.))
                    .items_center()
                    .text_color(muted)
                    .child(Icon::empty().path("icons/bookmark.svg").size_5())
                    .child(
                        div()
                            .text_sm()
                            .text_center()
                            .child(t("savedMessages.empty")),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_center()
                            .child(t("savedMessages.emptyHint")),
                    )
            });
        }
        let mut list = v_flex()
            .id("saved-list")
            .flex_1()
            .min_h_0()
            .w_full()
            .overflow_y_scrollbar();
        for item in &saved.items {
            let label = state
                .rooms
                .iter()
                .find(|room| room.room_id == item.room_id)
                .map(|room| room.display_label.clone())
                .unwrap_or_else(|| item.room_id.clone());
            list = list.child(self.row(item, label, cx));
        }
        view.child(list)
    }
}
