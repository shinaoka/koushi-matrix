//! The room's threads, its pinned messages, and the account's saved messages.

use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    component::{
        ActiveTheme as _, Disableable as _, Icon, IconName, Sizable as _,
        button::{Button, ButtonVariants as _},
        h_flex, v_flex,
    },
    *,
};
use koushi_gpui_bridge::{
    protocol::{AccountCommand, AppCommand, CoreCommand, RoomCommand, SavedMessagesRequest},
    state::{
        EventNavigationSource, PinOperationState, PinnedEvent, PinnedEventState,
        SavedMessagesLoadState, SavedMessagesOperationState, ThreadOpenIntent, ThreadsListItem,
        ThreadsListScope, ThreadsListState,
    },
};

use super::ui::{body, jump};
use crate::ui::{list_row, note, problem};
use crate::{
    i18n::{t, tf, tn},
    sidebar::dispatch,
    store::Store,
};

// ── Threads ────────────────────────────────────────────────────────────────

pub struct ThreadsPanel {
    store: Entity<Store>,
    room_id: String,
    _subscriptions: Vec<Subscription>,
}

impl ThreadsPanel {
    pub fn new(store: Entity<Store>, room_id: String, cx: &mut Context<Self>) -> Self {
        let scope = scope_from_key(&room_id);
        dispatch(&store, cx, "load the threads", |request_id| {
            CoreCommand::App(AppCommand::OpenThreadsList { request_id, scope })
        });
        let observe = cx.observe(&store, |_, _, cx| cx.notify());
        let release = cx.on_release(|this, cx| {
            dispatch(&this.store, cx, "close the threads", |request_id| {
                CoreCommand::App(AppCommand::CloseThreadsList { request_id })
            });
        });
        Self {
            store,
            room_id,
            _subscriptions: vec![observe, release],
        }
    }

    fn paginate(&self, cx: &mut Context<Self>) {
        let scope = scope_from_key(&self.room_id);
        dispatch(&self.store, cx, "load more threads", |request_id| {
            CoreCommand::App(AppCommand::PaginateThreadsList { request_id, scope })
        });
    }
}

/// The list's scope from the key `Panel::Threads` carries: `home`,
/// `space:<id>`, or a room id (as the shipped `threadsListScopeFromKey`).
pub(crate) fn scope_from_key(key: &str) -> ThreadsListScope {
    if key == "home" {
        ThreadsListScope::Home
    } else if let Some(space_id) = key.strip_prefix("space:") {
        ThreadsListScope::Space {
            space_id: space_id.to_owned(),
        }
    } else {
        ThreadsListScope::Room {
            room_id: key.to_owned(),
        }
    }
}

fn thread_row(item: &ThreadsListItem, store: &Entity<Store>, cx: &App) -> Stateful<Div> {
    let muted = cx.theme().muted_foreground;
    let (room_id, root) = (item.room_id.clone(), item.root_event_id.clone());
    let store = store.clone();
    let preview = if item.root_sender.is_empty() {
        t("threads.openUnreadRoot")
    } else {
        item.root_body_preview
            .clone()
            .map(SharedString::from)
            .unwrap_or_else(|| t("activity.noPreview"))
    };
    let meta = if item.root_sender.is_empty() {
        String::new()
    } else {
        let mut parts = vec![
            item.root_sender_label
                .clone()
                .unwrap_or_else(|| item.root_sender.clone()),
        ];
        if let Some(latest) = &item.latest_body_preview {
            let who = item
                .latest_sender_label
                .clone()
                .unwrap_or_else(|| item.latest_sender.clone().unwrap_or_default());
            parts.push(format!("{who}: {latest}"));
        }
        parts.push(tn("threads.replyCount", u64::from(item.reply_count)).to_string());
        parts.join(" · ")
    };
    list_row(
        SharedString::from(format!("thread-{}", item.root_event_id)),
        false,
        cx,
    )
    .flex_none()
    .on_click(move |_, _, cx| {
        let (room_id, root_event_id) = (room_id.clone(), root.clone());
        dispatch(&store, cx, "open the thread", |request_id| {
            CoreCommand::App(AppCommand::OpenThread {
                request_id,
                room_id,
                root_event_id,
                intent: ThreadOpenIntent::ExistingThread,
            })
        });
    })
    .child(
        Icon::empty()
            .path("icons/message-square-text.svg")
            .text_color(muted),
    )
    .child(
        v_flex()
            .flex_1()
            .min_w_0()
            .child(div().text_sm().line_clamp(2).child(preview))
            .when(!meta.is_empty(), |this| {
                this.child(div().text_xs().text_color(muted).truncate().child(meta))
            }),
    )
    .when(item.unread_count > 0, |this| {
        this.child(unread_badge(item.unread_count, cx))
    })
}

fn unread_badge(count: u32, cx: &App) -> Div {
    let theme = cx.theme();
    div()
        .flex_none()
        .px_1p5()
        .rounded_full()
        .text_xs()
        .bg(theme.primary)
        .text_color(theme.primary_foreground)
        .child(if count > 99 {
            "99+".to_owned()
        } else {
            count.to_string()
        })
}

impl Render for ThreadsPanel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let state = self.store.read(cx).state().clone();
        let list = &state.threads_list;
        let mine = list.room_id() == Some(self.room_id.as_str());
        let mut view = body("threads-panel").p_0().gap_0();
        if !mine
            || matches!(
                list,
                ThreadsListState::Closed | ThreadsListState::Loading { .. }
            )
        {
            return view.child(note(t("threads.loading"), cx));
        }
        let (items, paginating, end) = match list {
            ThreadsListState::Open {
                items,
                is_paginating,
                end_reached,
                ..
            } => (items.as_slice(), *is_paginating, *end_reached),
            ThreadsListState::Failed { items, .. } => {
                view = view.child(problem(t("threads.error"), cx).p_3());
                (items.as_slice(), false, true)
            }
            _ => (&[][..], false, true),
        };
        if items.is_empty() && !matches!(list, ThreadsListState::Failed { .. }) {
            return view.child(note(t("threads.empty"), cx));
        }
        for item in items {
            view = view.child(thread_row(item, &self.store, cx));
        }
        view.when(paginating, |this| {
            this.child(note(t("threads.loading"), cx))
        })
        .when(!end && !paginating, |this| {
            this.child(
                div().p_3().child(
                    Button::new("threads-more")
                        .label(t("composer.gifLoadMore"))
                        .on_click(cx.listener(|this, _, _, cx| this.paginate(cx))),
                ),
            )
        })
    }
}

// ── Pinned ─────────────────────────────────────────────────────────────────

pub struct PinnedPanel {
    store: Entity<Store>,
    room_id: String,
    _subscriptions: Vec<Subscription>,
}

impl PinnedPanel {
    pub fn new(store: Entity<Store>, room_id: String, cx: &mut Context<Self>) -> Self {
        let observe = cx.observe(&store, |_, _, cx| cx.notify());
        Self {
            store,
            room_id,
            _subscriptions: vec![observe],
        }
    }
}

fn pinned_row(
    event: &PinnedEvent,
    room_id: &str,
    store: &Entity<Store>,
    busy: bool,
    cx: &App,
) -> Stateful<Div> {
    let muted = cx.theme().muted_foreground;
    let text = match event.state {
        PinnedEventState::UnableToDecrypt => t("timeline.pinnedEventUnableToDecrypt"),
        PinnedEventState::Unavailable => t("timeline.pinnedEventUnavailable"),
        PinnedEventState::Ready => event
            .body_preview
            .clone()
            .map(SharedString::from)
            .unwrap_or_else(|| t("activity.noPreview")),
    };
    let meta = [
        event
            .sender_label
            .clone()
            .or_else(|| event.sender.clone())
            .unwrap_or_default(),
        event
            .timestamp_ms
            .map(crate::format::moment)
            .unwrap_or_default(),
    ]
    .into_iter()
    .filter(|part| !part.is_empty())
    .collect::<Vec<_>>()
    .join(" · ");
    let (room, event_id) = (room_id.to_owned(), event.event_id.clone());
    let (unpin_room, unpin_event) = (room.clone(), event.event_id.clone());
    let (jump_store, unpin_store) = (store.clone(), store.clone());
    list_row(
        SharedString::from(format!("pin-{}", event.event_id)),
        false,
        cx,
    )
    .flex_none()
    .on_click(move |_, window, cx| {
        jump(
            &jump_store,
            room.clone(),
            event_id.clone(),
            EventNavigationSource::Pinned,
            window,
            cx,
        )
    })
    .child(
        v_flex()
            .flex_1()
            .min_w_0()
            .child(div().text_sm().line_clamp(3).child(text))
            .when(!meta.is_empty(), |this| {
                this.child(div().text_xs().text_color(muted).truncate().child(meta))
            }),
    )
    .child(
        Button::new(SharedString::from(format!("unpin-{}", event.event_id)))
            .ghost()
            .small()
            .icon(IconName::Close)
            .tooltip(t("timeline.pinnedMessage"))
            .disabled(busy)
            .on_click(move |_, _, cx| {
                cx.stop_propagation();
                let (room_id, event_id) = (unpin_room.clone(), unpin_event.clone());
                dispatch(&unpin_store, cx, "unpin the message", |request_id| {
                    CoreCommand::Room(RoomCommand::UnpinEvent {
                        request_id,
                        room_id,
                        event_id,
                    })
                });
            }),
    )
}

impl Render for PinnedPanel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let state = self.store.read(cx).state().clone();
        let interactions = state.room_interactions.get(&self.room_id);
        let busy = interactions.is_some_and(|i| {
            matches!(&i.pin_operation, PinOperationState::Pending { room_id, .. } if *room_id == self.room_id)
        });
        let failed = interactions.is_some_and(|i| {
            matches!(&i.pin_operation, PinOperationState::Failed { room_id, .. } if *room_id == self.room_id)
        });
        let events = interactions
            .map(|i| i.pinned_events.as_slice())
            .unwrap_or(&[]);
        let mut view = body("pinned-panel").p_0().gap_0();
        if events.is_empty() {
            return view.child(note(t("timeline.pinnedMessagesEmpty"), cx));
        }
        if failed {
            view = view.child(problem(t("room.operationFailed"), cx).p_3());
        }
        for event in events {
            view = view.child(pinned_row(event, &self.room_id, &self.store, busy, cx));
        }
        view
    }
}

// ── Saved messages ─────────────────────────────────────────────────────────

pub struct SavedPanel {
    store: Entity<Store>,
    _subscriptions: Vec<Subscription>,
}

impl SavedPanel {
    pub fn new(store: Entity<Store>, cx: &mut Context<Self>) -> Self {
        let this = Self {
            store: store.clone(),
            _subscriptions: vec![cx.observe(&store, |_, _, cx| cx.notify())],
        };
        this.refresh(cx);
        this
    }

    fn refresh(&self, cx: &mut Context<Self>) {
        dispatch(&self.store, cx, "load the saved messages", |request_id| {
            CoreCommand::Account(AccountCommand::SavedMessages {
                request_id,
                request: SavedMessagesRequest::List,
            })
        });
    }
}

impl Render for SavedPanel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let state = self.store.read(cx).state().clone();
        let saved = &state.saved_messages;
        let loading = matches!(saved.load, SavedMessagesLoadState::Loading { .. });
        let muted = cx.theme().muted_foreground;
        let mut view = body("saved-panel").p_0().gap_0().child(
            h_flex().p_3().justify_end().child(
                Button::new("saved-refresh")
                    .label(t("savedMessages.refresh"))
                    .disabled(loading)
                    .on_click(cx.listener(|this, _, _, cx| this.refresh(cx))),
            ),
        );
        if loading && saved.items.is_empty() {
            return view.child(note(t("savedMessages.loading"), cx));
        }
        if loading {
            view = view.child(note(t("savedMessages.refreshing"), cx));
        }
        if let SavedMessagesOperationState::Working { operation, .. } = &saved.operation {
            use koushi_gpui_bridge::state::SavedMessagesOperation as Op;
            view = view.child(note(
                t(match operation {
                    Op::Save => "savedMessages.saving",
                    Op::Unsave => "savedMessages.unsaving",
                }),
                cx,
            ));
        }
        if matches!(saved.load, SavedMessagesLoadState::Failed { .. }) {
            view = view.child(
                v_flex()
                    .p_3()
                    .gap_2()
                    .child(problem(t("savedMessages.loadFailed"), cx))
                    .child(
                        Button::new("saved-retry")
                            .label(t("savedMessages.retry"))
                            .on_click(cx.listener(|this, _, _, cx| this.refresh(cx))),
                    ),
            );
        }
        if matches!(saved.operation, SavedMessagesOperationState::Failed { .. }) {
            view = view.child(problem(t("savedMessages.operationFailed"), cx).p_3());
        }
        if saved.items.is_empty() && !loading {
            return view.child(
                v_flex()
                    .p_4()
                    .gap_1()
                    .items_center()
                    .child(div().text_sm().child(t("savedMessages.empty")))
                    .child(
                        div()
                            .text_xs()
                            .text_color(muted)
                            .text_center()
                            .child(t("savedMessages.emptyHint")),
                    ),
            );
        }
        for item in &saved.items {
            let label = state
                .rooms
                .iter()
                .find(|room| room.room_id == item.room_id)
                .map(|room| room.display_label.clone())
                .unwrap_or_else(|| item.room_id.clone());
            let (room, event) = (item.room_id.clone(), item.event_id.clone());
            let (unsave_room, unsave_event) = (room.clone(), event.clone());
            let (jump_store, unsave_store) = (self.store.clone(), self.store.clone());
            view = view.child(
                list_row(
                    SharedString::from(format!("saved-{}", item.event_id)),
                    false,
                    cx,
                )
                .flex_none()
                .on_click(move |_, window, cx| {
                    jump(
                        &jump_store,
                        room.clone(),
                        event.clone(),
                        EventNavigationSource::Activity,
                        window,
                        cx,
                    )
                })
                .child(
                    v_flex()
                        .flex_1()
                        .min_w_0()
                        .child(div().text_sm().truncate().child(label))
                        .child(div().text_xs().text_color(muted).child(tf(
                            "savedMessages.savedAt",
                            &[("time", &crate::format::moment(item.ts))],
                        ))),
                )
                .child(
                    Button::new(SharedString::from(format!("unsave-{}", item.event_id)))
                        .ghost()
                        .small()
                        .icon(IconName::Close)
                        .tooltip(t("savedMessages.unsaveAction"))
                        .on_click(move |_, _, cx| {
                            cx.stop_propagation();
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
                ),
            );
        }
        view
    }
}

#[cfg(test)]
mod scope_tests {
    use super::*;

    #[core::prelude::v1::test]
    fn the_key_names_home_a_space_or_a_room() {
        assert_eq!(scope_from_key("home"), ThreadsListScope::Home);
        assert_eq!(
            scope_from_key("space:!s:example.invalid"),
            ThreadsListScope::Space {
                space_id: "!s:example.invalid".into()
            }
        );
        assert_eq!(
            scope_from_key("!r:example.invalid"),
            ThreadsListScope::Room {
                room_id: "!r:example.invalid".into()
            }
        );
    }
}
