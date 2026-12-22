//! Activity: recent events and unread conversations across rooms.

use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    component::{
        ActiveTheme as _, Disableable as _, Selectable as _, Sizable as _,
        button::{Button, ButtonVariants as _},
        h_flex, v_flex,
    },
    *,
};
use koushi_gpui_bridge::{
    protocol::{AppCommand, CoreCommand, RoomCommand},
    state::{
        ActivityMarkReadState, ActivityMarkReadTarget, ActivityResolutionState, ActivityRow,
        ActivityRowKind, ActivityState, ActivityStream, ActivityTab, EventNavigationSource,
    },
};

use super::ui::{body, jump};
use crate::ui::{list_row, note, problem};
use crate::{avatar, i18n::t, sidebar::dispatch, store::Store};

pub struct ActivityPanel {
    store: Entity<Store>,
    _subscriptions: Vec<Subscription>,
}

impl ActivityPanel {
    pub fn new(store: Entity<Store>, cx: &mut Context<Self>) -> Self {
        dispatch(&store, cx, "load the activity", |request_id| {
            CoreCommand::App(AppCommand::OpenActivity { request_id })
        });
        let observe = cx.observe(&store, |_, _, cx| cx.notify());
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

    fn mark(&self, target: ActivityMarkReadTarget, cx: &mut Context<Self>) {
        dispatch(&self.store, cx, "mark as read", |request_id| {
            CoreCommand::App(AppCommand::MarkActivityRead { request_id, target })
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

    fn activity_row(
        &self,
        item: &ActivityRow,
        index: usize,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let theme = cx.theme().clone();
        let muted = theme.muted_foreground;
        let who = item.sender_label.clone().or_else(|| item.sender_id.clone());
        let preview = match item.kind {
            ActivityRowKind::RoomUnread => t("activity.unread"),
            ActivityRowKind::Event => item
                .preview
                .clone()
                .map(SharedString::from)
                .unwrap_or_else(|| t("activity.noPreview")),
        };
        let (store, room, event) = (
            self.store.clone(),
            item.room_id.clone(),
            item.event_id.clone(),
        );
        let picture = item.sender_avatar.clone();
        let mark = item
            .event_id
            .clone()
            .map(|event| ActivityMarkReadTarget::Room {
                room_id: item.room_id.clone(),
                up_to_event_id: event,
            });
        list_row(SharedString::from(format!("activity-{index}")), false, cx)
            .flex_none()
            .on_click(move |_, window, cx| match &event {
                Some(event) => jump(
                    &store,
                    room.clone(),
                    event.clone(),
                    EventNavigationSource::Activity,
                    window,
                    cx,
                ),
                None => {
                    let room_id = room.clone();
                    dispatch(&store, cx, "open the room", |request_id| {
                        CoreCommand::Room(RoomCommand::SelectRoom {
                            request_id,
                            room_id,
                        })
                    });
                    if super::ui::narrow(window) {
                        super::close(cx);
                    }
                }
            })
            .child(avatar::avatar(
                &self.store,
                picture.as_ref(),
                who.as_deref().unwrap_or(&item.room_label),
                item.sender_id.as_deref().unwrap_or(&item.room_id),
                32.,
                cx,
            ))
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .child(
                        h_flex()
                            .gap_2()
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .truncate()
                                    .text_sm()
                                    .font_weight(if item.unread {
                                        FontWeight::SEMIBOLD
                                    } else {
                                        FontWeight::NORMAL
                                    })
                                    .child(item.room_label.clone()),
                            )
                            .child(
                                div()
                                    .flex_none()
                                    .text_xs()
                                    .text_color(muted)
                                    .child(crate::format::moment(item.timestamp_ms)),
                            ),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(muted)
                            .line_clamp(2)
                            .child(match who {
                                Some(who) if item.kind == ActivityRowKind::Event => {
                                    format!("{who}: {preview}")
                                }
                                _ => preview.to_string(),
                            }),
                    ),
            )
            .when(item.highlight, |this| {
                this.child(badge(
                    t("activity.highlightBadge"),
                    theme.danger,
                    theme.danger_foreground,
                ))
            })
            .when(item.unread && !item.highlight, |this| {
                this.child(badge(
                    t("activity.unreadBadge"),
                    theme.primary,
                    theme.primary_foreground,
                ))
            })
            .when_some(mark.filter(|_| item.unread), |this, target| {
                this.child(
                    Button::new(SharedString::from(format!("activity-read-{index}")))
                        .ghost()
                        .xsmall()
                        .label(t("activity.markRoomRead"))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            cx.stop_propagation();
                            this.mark(target.clone(), cx)
                        })),
                )
            })
    }
}

fn badge(text: SharedString, bg: Hsla, fg: Hsla) -> Div {
    div()
        .flex_none()
        .px_1p5()
        .rounded_full()
        .text_xs()
        .bg(bg)
        .text_color(fg)
        .child(text)
}

impl Render for ActivityPanel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let state = self.store.read(cx).state().clone();
        let mut view = body("activity-panel").p_0().gap_0();
        let ActivityState::Open {
            active_tab,
            recent,
            unread,
            mark_read,
        } = &state.activity
        else {
            return view.child(note(t("activity.loading"), cx));
        };
        let stream: &ActivityStream = match active_tab {
            ActivityTab::Recent => recent,
            ActivityTab::Unread => unread,
        };
        let active = *active_tab;
        let marking = matches!(mark_read, ActivityMarkReadState::Pending { .. });
        view = view.child(
            h_flex()
                .p_3()
                .gap_2()
                .items_center()
                .child(
                    h_flex().flex_1().gap_1().children(
                        [
                            (ActivityTab::Recent, "activity.recent"),
                            (ActivityTab::Unread, "activity.unread"),
                        ]
                        .map(|(tab, id)| {
                            Button::new(SharedString::from(id))
                                .small()
                                .label(t(id))
                                .selected(active == tab)
                                .on_click(cx.listener(move |this, _, _, cx| this.set_tab(tab, cx)))
                        }),
                    ),
                )
                .child(
                    Button::new("activity-read-all")
                        .small()
                        .label(t("activity.markAllRead"))
                        .disabled(marking)
                        .on_click(
                            cx.listener(|this, _, _, cx| {
                                this.mark(ActivityMarkReadTarget::All, cx)
                            }),
                        ),
                ),
        );
        if matches!(mark_read, ActivityMarkReadState::Failed { .. }) {
            view = view.child(problem(t("activity.markReadFailed"), cx).px_3().pb_2());
        }
        match stream.resolution {
            ActivityResolutionState::Resolving { .. } => {
                view = view.child(note(t("activity.resolvingUnread"), cx));
            }
            ActivityResolutionState::Failed { .. } => {
                view = view.child(
                    v_flex()
                        .px_3()
                        .pb_2()
                        .gap_2()
                        .child(problem(t("activity.resolveFailed"), cx))
                        .child(
                            Button::new("activity-retry")
                                .small()
                                .label(t("activity.retryResolution"))
                                .on_click(cx.listener(|this, _, _, cx| {
                                    dispatch(&this.store, cx, "retry", |request_id| {
                                        CoreCommand::App(AppCommand::RetryActivityResolution {
                                            request_id,
                                        })
                                    });
                                })),
                        ),
                );
            }
            ActivityResolutionState::Idle => {}
        }
        if stream.rows.is_empty() {
            return view.child(note(
                t(if active == ActivityTab::Recent {
                    "activity.noRecent"
                } else {
                    "activity.noUnread"
                }),
                cx,
            ));
        }
        for (index, item) in stream.rows.iter().enumerate() {
            view = view.child(self.activity_row(item, index, cx));
        }
        if let Some(cursor) = stream.next_batch.clone() {
            view = view.child(
                div().p_3().child(
                    Button::new("activity-more")
                        .label(t("activity.loadMore"))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.paginate(active, Some(cursor.clone()), cx)
                        })),
                ),
            );
        }
        view
    }
}
