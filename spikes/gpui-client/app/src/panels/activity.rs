//! Activity as a main-pane view (`ActivityPane`): recent events and rooms
//! with unread messages across the account. Core owns the rows and counts.

use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    component::{
        ActiveTheme as _, Icon, button::Button, h_flex, scroll::ScrollableElement as _, v_flex,
    },
    *,
};
use koushi_gpui_bridge::{
    protocol::{AppCommand, CoreCommand, RoomCommand},
    state::{
        ActivityMarkReadState, ActivityResolutionState, ActivityRow, ActivityRowKind,
        ActivityState, ActivityStream, ActivityTab, EventNavigationSource, ThreadOpenIntent,
    },
};

use super::ui::{Close, main_header, tab, tab_strip};
use crate::ui::note;
use crate::{avatar, i18n::t, sidebar::dispatch, store::Store, theme::tokens};

pub struct ActivityView {
    store: Entity<Store>,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<Close> for ActivityView {}

impl ActivityView {
    pub fn new(store: Entity<Store>, _: &mut Window, cx: &mut Context<Self>) -> Self {
        dispatch(&store, cx, "load the activity", |request_id| {
            CoreCommand::App(AppCommand::OpenActivity { request_id })
        });
        let observe = cx.observe(&store, |_, _, cx| cx.notify());
        // Whoever drops the view (the window, after `Close`) closes it in Core.
        let release = cx.on_release(|this, cx| {
            dispatch(&this.store, cx, "close the activity", |request_id| {
                CoreCommand::App(AppCommand::CloseActivity { request_id })
            });
        });
        Self {
            store,
            _subscriptions: vec![observe, release],
        }
    }

    fn set_tab(&self, tab: ActivityTab, cx: &mut Context<Self>) {
        dispatch(&self.store, cx, "change the activity view", |request_id| {
            CoreCommand::App(AppCommand::SetActivityTab { request_id, tab })
        });
    }

    fn paginate(&self, tab: ActivityTab, cursor: Option<String>, cx: &mut Context<Self>) {
        dispatch(&self.store, cx, "load more activity", |request_id| {
            CoreCommand::App(AppCommand::PaginateActivity {
                request_id,
                tab,
                cursor,
            })
        });
    }

    /// A message of a thread opens the thread, anything else the room at the
    /// message; a room without a message just opens.
    fn open_row(&self, row: &ActivityRow, window: &Window, cx: &mut App) {
        let (room_id, store) = (row.room_id.clone(), &self.store);
        match (&row.event_id, &row.thread_root_event_id) {
            (Some(_), Some(root)) => {
                let root_event_id = root.clone();
                dispatch(store, cx, "open the thread", |request_id| {
                    CoreCommand::App(AppCommand::OpenThread {
                        request_id,
                        room_id,
                        root_event_id,
                        intent: ThreadOpenIntent::ExistingThread,
                    })
                });
            }
            (Some(event), None) => super::ui::jump(
                store,
                room_id,
                event.clone(),
                EventNavigationSource::Activity,
                window,
                cx,
            ),
            (None, _) => dispatch(store, cx, "open the room", |request_id| {
                CoreCommand::Room(RoomCommand::SelectRoom {
                    request_id,
                    room_id,
                })
            }),
        }
    }

    fn row(&self, index: usize, item: &ActivityRow, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let hover = theme.list_hover;
        let faint = rgb(tokens(cx).faint);
        let placeholder = item.kind == ActivityRowKind::RoomUnread;
        let sender = item
            .sender_label
            .clone()
            .map(SharedString::from)
            .unwrap_or_else(|| t("timeline.replyQuoteUnknownSender"));
        let row = item.clone();
        let mut body = v_flex().flex_1().min_w_0().gap(px(2.));
        let picture = if placeholder {
            avatar::avatar(&self.store, None, &item.room_label, &item.room_id, 32., cx)
        } else {
            avatar::avatar(
                &self.store,
                item.sender_avatar.as_ref(),
                &sender,
                item.sender_id.as_deref().unwrap_or(&item.room_id),
                32.,
                cx,
            )
        };
        if placeholder {
            body = body
                .child(strong(item.room_label.clone().into()))
                .when(item.unread, |this| {
                    this.child(small(t("activity.unreadBadge"), theme.muted_foreground))
                });
        } else {
            let context = if item.context_label.is_empty() {
                &item.room_label
            } else {
                &item.context_label
            };
            body = body
                .child(strong(sender))
                .child(small(context.clone().into(), theme.muted_foreground))
                .child(
                    crate::preview::line(
                        &item
                            .preview
                            .clone()
                            .unwrap_or_else(|| t("activity.noPreview").to_string()),
                        &item.preview_formulas,
                        14.,
                        theme.foreground,
                    )
                    .line_height(relative(1.4)),
                );
        }
        h_flex()
            .id(SharedString::from(format!("activity-{index}")))
            .test_support()
            .w_full()
            .flex_none()
            .min_h(px(64.))
            .px(px(16.))
            .py(px(10.))
            .gap_3()
            .items_start()
            .border_b_1()
            .border_color(theme.border)
            .cursor_pointer()
            .when(item.unread, |this| this.bg(theme.accent))
            .when(item.highlight && !placeholder, |this| {
                this.border_l_3()
                    .border_color(rgb(tokens(cx).mention))
                    .pl(px(13.))
            })
            .hover(move |this| this.bg(hover))
            .child(picture)
            .child(body)
            .when(!placeholder, |this| {
                this.child(
                    v_flex()
                        .flex_none()
                        .items_end()
                        .gap_1()
                        .text_xs()
                        .text_color(theme.muted_foreground)
                        .when(item.unread, |this| this.child(t("activity.unreadBadge")))
                        .when(item.highlight, |this| {
                            this.child(t("activity.highlightBadge"))
                        }),
                )
                .child(
                    div()
                        .flex_none()
                        .text_xs()
                        .text_color(faint)
                        .child(crate::format::moment(item.timestamp_ms)),
                )
            })
            .on_click(cx.listener(move |this, _, window, cx| {
                this.open_row(&row, window, cx);
            }))
    }
}

fn strong(text: SharedString) -> Div {
    div()
        .truncate()
        .text_sm()
        .font_weight(FontWeight::SEMIBOLD)
        .child(text)
}

fn small(text: SharedString, colour: Hsla) -> Div {
    div().truncate().text_xs().text_color(colour).child(text)
}

impl Render for ActivityView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let state = self.store.read(cx).state().clone();
        let (active, content) = match &state.activity {
            ActivityState::Open {
                active_tab,
                recent,
                unread,
                mark_read,
            } => (*active_tab, Some((recent, unread, mark_read))),
            ActivityState::Opening { tab, .. } => (*tab, None),
            ActivityState::Closed { last_selected_tab } => (*last_selected_tab, None),
        };
        let danger = cx.theme().danger;
        let handle = cx.entity();
        let mut scroll = v_flex()
            .flex_1()
            .min_h_0()
            .w_full()
            .overflow_y_scrollbar()
            .id("activity-scroll");
        let mut footer = None;
        match content {
            None => scroll = scroll.child(note(t("activity.loading"), cx).py(px(60.))),
            Some((recent, unread, _)) => {
                let stream: &ActivityStream = match active {
                    ActivityTab::Recent => recent,
                    ActivityTab::Unread => unread,
                };
                // The unread stream resolves the history that Recent shows.
                let resolution = (active == ActivityTab::Recent).then_some(unread.resolution);
                let rows: Vec<&ActivityRow> = stream
                    .rows
                    .iter()
                    .filter(|row| {
                        active == ActivityTab::Recent || row.kind == ActivityRowKind::RoomUnread
                    })
                    .collect();
                match resolution {
                    Some(ActivityResolutionState::Resolving { .. }) => {
                        scroll = scroll.child(note(t("activity.resolvingUnread"), cx).py(px(60.)));
                    }
                    Some(ActivityResolutionState::Failed { .. }) => {
                        scroll = scroll.child(
                            v_flex()
                                .items_center()
                                .gap_2()
                                .py(px(60.))
                                .child(
                                    div()
                                        .text_sm()
                                        .text_color(danger)
                                        .child(t("activity.resolveFailed")),
                                )
                                .child(
                                    Button::new("activity-retry")
                                        .label(t("activity.retryResolution"))
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            dispatch(&this.store, cx, "retry", |request_id| {
                                                CoreCommand::App(
                                                    AppCommand::RetryActivityResolution {
                                                        request_id,
                                                    },
                                                )
                                            });
                                        })),
                                ),
                        );
                    }
                    _ if rows.is_empty() => {
                        scroll = scroll.child(
                            v_flex()
                                .items_center()
                                .gap_2()
                                .py(px(80.))
                                .text_color(cx.theme().muted_foreground)
                                .child(Icon::empty().path("icons/clock-3.svg").size_8())
                                .child(div().text_sm().child(t(
                                    if active == ActivityTab::Recent {
                                        "activity.noRecent"
                                    } else {
                                        "activity.noUnread"
                                    },
                                ))),
                        );
                    }
                    _ => {}
                }
                for (index, item) in rows.into_iter().enumerate() {
                    scroll = scroll.child(self.row(index, item, cx));
                }
                if let Some(cursor) = stream.next_batch.clone() {
                    footer = Some(
                        h_flex()
                            .w_full()
                            .flex_none()
                            .justify_center()
                            .px(px(20.))
                            .pt_2()
                            .pb(px(14.))
                            .border_t_1()
                            .border_color(cx.theme().border)
                            .child(
                                Button::new("activity-more")
                                    .label(t("activity.loadMore"))
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.paginate(active, Some(cursor.clone()), cx)
                                    })),
                            ),
                    );
                }
            }
        }
        let failed = matches!(content, Some((_, _, ActivityMarkReadState::Failed { .. })));
        v_flex()
            .id("activity-view")
            .size_full()
            .min_w_0()
            .child(main_header(
                "icons/clock-3.svg",
                t("workspace.activity"),
                "activity-close",
                move |_, cx| handle.update(cx, |_, cx| cx.emit(Close)),
                cx,
            ))
            .child(
                tab_strip(t("activity.tabs"), cx).children(
                    [
                        (ActivityTab::Recent, "activity.recent"),
                        (ActivityTab::Unread, "activity.unread"),
                    ]
                    .map(|(tab_id, id)| {
                        let handle = cx.entity();
                        tab(
                            id,
                            t(id),
                            active == tab_id,
                            move |_, cx| handle.update(cx, |this, cx| this.set_tab(tab_id, cx)),
                            cx,
                        )
                    }),
                ),
            )
            .when(failed, |this| {
                this.child(
                    div()
                        .px(px(20.))
                        .py_2()
                        .border_b_1()
                        .border_color(cx.theme().border)
                        .text_sm()
                        .font_weight(FontWeight::BOLD)
                        .text_color(danger)
                        .child(t("activity.markReadFailed")),
                )
            })
            .child(scroll)
            .children(footer)
    }
}
