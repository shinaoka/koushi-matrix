//! The window: session screens, or sidebar + room + thread.

use gpui_kit::{
    component::{
        ActiveTheme as _, IconName, Sizable as _, WindowExt as _,
        button::{Button, ButtonVariants as _},
        h_flex, v_flex,
    },
    *,
};
use koushi_gpui_bridge::{
    account_key,
    protocol::{AppCommand, CoreCommand, TimelineItemId, TimelineKey, TimelineKind},
    state::{
        EventNavigationSource, EventNavigationState, MissingTargetPolicy, SessionState,
        ThreadOpenIntent, ThreadPaneState,
    },
};

use crate::{
    Login,
    composer::Composer,
    media::MediaCache,
    row::RowEvent,
    session::SessionView,
    sidebar::{Sidebar, SidebarEvent},
    store::{Store, StoreEvent},
    timeline_view::TimelineView,
};

/// A timeline with its composer.
struct Pane {
    timeline: Entity<TimelineView>,
    composer: Entity<Composer>,
    _subscription: Subscription,
}

pub struct KoushiApp {
    store: Entity<Store>,
    media: Entity<MediaCache>,
    session: Entity<SessionView>,
    sidebar: Entity<Sidebar>,
    room: Option<Pane>,
    thread: Option<Pane>,
    revealed_generation: Option<u64>,
    _subscriptions: Vec<Subscription>,
}

impl KoushiApp {
    pub fn new(
        store: Entity<Store>,
        login: Option<Login>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let media = cx.new(|_| MediaCache::new(store.clone()));
        let session = cx.new(|cx| SessionView::new(store.clone(), login, window, cx));
        let sidebar = cx.new(|cx| Sidebar::new(store.clone(), window, cx));
        let subscriptions = vec![
            cx.observe_in(&store, window, |this, _, window, cx| {
                this.sync_panes(window, cx)
            }),
            cx.subscribe_in(&store, window, |this, _, event, window, cx| {
                if let StoreEvent::Failed {
                    request_id,
                    failure,
                } = event
                    && let Some(action) = this.store.update(cx, |s, _| s.take_watched(request_id))
                {
                    window.push_notification(format!("Could not {action} ({failure:?})"), cx);
                }
            }),
            cx.subscribe(&sidebar, |this, _, event, cx| match event {
                SidebarEvent::OpenRoom(room_id) => {
                    this.store.read(cx).bridge().select_room(room_id.clone());
                }
                SidebarEvent::OpenSearch | SidebarEvent::OpenSettings => {}
            }),
        ];
        Self {
            store,
            media,
            session,
            sidebar,
            room: None,
            thread: None,
            revealed_generation: None,
            _subscriptions: subscriptions,
        }
    }

    /// Core decides which room, anchor and thread are open; the panes follow it.
    fn sync_panes(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let state = self.store.read(cx).state().clone();
        let account = account_key(&state);
        let anchor = state
            .navigation
            .main_timeline_anchor
            .as_ref()
            .map(|a| a.event_id.clone());
        let room = account
            .clone()
            .zip(state.navigation.active_room_id.clone())
            .map(|(account_key, room_id)| TimelineKey {
                account_key,
                kind: match &anchor {
                    Some(event_id) => TimelineKind::Focused {
                        room_id,
                        event_id: event_id.clone(),
                    },
                    None => TimelineKind::Room { room_id },
                },
            });
        let thread = match (&state.thread, account) {
            (
                ThreadPaneState::Open {
                    room_id,
                    root_event_id,
                    ..
                },
                Some(account_key),
            ) => Some(TimelineKey {
                account_key,
                kind: TimelineKind::Thread {
                    room_id: room_id.clone(),
                    root_event_id: root_event_id.clone(),
                },
            }),
            _ => None,
        };
        if self.room.as_ref().map(|p| p.timeline.read(cx).key()) != room.as_ref() {
            let previous = self.room.take();
            self.room = room.map(|key| self.open_pane(key, previous, window, cx));
            if let (Some(pane), Some(event_id)) = (&self.room, anchor) {
                pane.timeline
                    .update(cx, |timeline, cx| timeline.reveal(&event_id, cx));
            }
        }
        if self.thread.as_ref().map(|p| p.timeline.read(cx).key()) != thread.as_ref() {
            self.thread = thread.map(|key| self.open_pane(key, None, window, cx));
        }
        if let EventNavigationState::InPlace {
            generation,
            event_id,
            ..
        } = &state.navigation.event_navigation
            && self.revealed_generation != Some(*generation)
        {
            self.revealed_generation = Some(*generation);
            if let Some(pane) = &self.room {
                pane.timeline
                    .update(cx, |timeline, cx| timeline.reveal(event_id, cx));
            }
        }
        cx.notify();
    }

    fn navigate_to(
        &self,
        room_id: String,
        event_id: String,
        source: EventNavigationSource,
        cx: &App,
    ) {
        self.store.read(cx).bridge().send(|request_id| {
            CoreCommand::App(AppCommand::NavigateToEvent {
                request_id,
                room_id,
                event_id,
                source,
                missing_target_policy: MissingTargetPolicy::Fail,
            })
        });
    }

    /// `previous` keeps its composer when only the anchor in the room changed.
    fn open_pane(
        &self,
        key: TimelineKey,
        previous: Option<Pane>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Pane {
        let (store, media) = (self.store.clone(), self.media.clone());
        let in_thread = matches!(key.kind, TimelineKind::Thread { .. });
        let timeline = cx.new(|cx| TimelineView::new(store.clone(), media, key.clone(), cx));
        let placeholder = if in_thread {
            "Reply in thread"
        } else {
            "Message"
        };
        let same_room =
            |pane: &Pane, cx: &App| pane.timeline.read(cx).key().room_id() == key.room_id();
        let composer = match previous.filter(|pane| same_room(pane, cx)) {
            Some(pane) => pane.composer,
            None => {
                let target = match &key.kind {
                    TimelineKind::Focused { room_id, .. } => {
                        TimelineKey::room(key.account_key.clone(), room_id.clone())
                    }
                    _ => key,
                };
                let composer =
                    cx.new(|cx| Composer::new(store, target, placeholder.into(), window, cx));
                composer.update(cx, |composer, cx| composer.focus(window, cx));
                composer
            }
        };
        let subscription = cx.subscribe_in(&timeline, window, {
            let composer = composer.clone();
            move |this, timeline, event, window, cx| match event {
                RowEvent::Reply(item) => {
                    composer.update(cx, |c, cx| c.reply_to(item.clone(), window, cx));
                }
                RowEvent::Edit(item) => {
                    composer.update(cx, |c, cx| c.edit(item.clone(), window, cx));
                }
                RowEvent::OpenThread { root_event_id } => {
                    let room_id = timeline.read(cx).key().room_id().to_owned();
                    let root_event_id = root_event_id.clone();
                    let known = timeline.read(cx).items().iter().any(|item| {
                        item.thread_summary.is_some()
                            && matches!(&item.id, TimelineItemId::Event { event_id } if *event_id == root_event_id)
                    });
                    let intent = if known {
                        ThreadOpenIntent::ExistingThread
                    } else {
                        ThreadOpenIntent::NewThreadDraft
                    };
                    this.store.read(cx).bridge().send(|request_id| {
                        CoreCommand::App(AppCommand::OpenThread {
                            request_id,
                            room_id,
                            root_event_id,
                            intent,
                        })
                    });
                }
                RowEvent::Reveal { event_id } => {
                    let loaded = timeline.read(cx).items().iter().any(|item| {
                        matches!(&item.id, TimelineItemId::Event { event_id: id } if id == event_id)
                    });
                    if loaded || in_thread {
                        timeline.update(cx, |t, cx| t.reveal(event_id, cx));
                    } else {
                        let room_id = timeline.read(cx).key().room_id().to_owned();
                        this.navigate_to(
                            room_id,
                            event_id.clone(),
                            EventNavigationSource::ReplyQuote,
                            cx,
                        );
                    }
                }
                RowEvent::OpenImage { .. } => {}
            }
        });
        Pane {
            timeline,
            composer,
            _subscription: subscription,
        }
    }

    fn room_title(&self, cx: &App) -> SharedString {
        let state = self.store.read(cx).state();
        state
            .navigation
            .active_room_id
            .as_ref()
            .and_then(|id| state.rooms.iter().find(|room| room.room_id == *id))
            .map(|room| room.display_label.clone().into())
            .unwrap_or_default()
    }
}

impl Render for KoushiApp {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let ready = matches!(
            self.store.read(cx).state().session,
            SessionState::Ready(_) | SessionState::Locked(_)
        );
        if !ready {
            return self.session.clone().into_any_element();
        }
        let border = cx.theme().border;
        let pane = |pane: &Pane| {
            v_flex()
                .flex_1()
                .min_w_0()
                .h_full()
                .child(pane.timeline.clone())
                .child(pane.composer.clone())
        };
        let header = |title: SharedString| {
            h_flex()
                .h(px(48.))
                .flex_none()
                .w_full()
                .px_4()
                .gap_2()
                .border_b_1()
                .border_color(border)
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(title),
                )
        };
        h_flex()
            .size_full()
            .items_start()
            .bg(cx.theme().background)
            .text_color(cx.theme().foreground)
            .child(
                div()
                    .w(px(260.))
                    .flex_none()
                    .h_full()
                    .border_r_1()
                    .border_color(border)
                    .child(self.sidebar.clone()),
            )
            .child(match &self.room {
                Some(room) => v_flex()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .child(header(self.room_title(cx)))
                    .child(pane(room).min_h_0()),
                None => v_flex()
                    .flex_1()
                    .h_full()
                    .items_center()
                    .justify_center()
                    .text_color(cx.theme().muted_foreground)
                    .child("Select a conversation"),
            })
            .children(self.thread.as_ref().map(|thread| {
                v_flex()
                    .w(px(380.))
                    .flex_none()
                    .h_full()
                    .border_l_1()
                    .border_color(border)
                    .child(
                        header("Thread".into()).child(
                            Button::new("close-thread")
                                .ghost()
                                .small()
                                .icon(IconName::Close)
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.store.read(cx).bridge().send(|request_id| {
                                        CoreCommand::App(AppCommand::CloseThread { request_id })
                                    });
                                })),
                        ),
                    )
                    .child(pane(thread).min_h_0())
            }))
            .into_any_element()
    }
}
