//! The window: session screens, or sidebar + room + thread.

use gpui_kit::{
    component::{
        ActiveTheme as _, IconName, Sizable as _, StyledExt as _, WindowExt as _,
        button::{Button, ButtonVariants as _},
        h_flex,
        spinner::Spinner,
        v_flex,
    },
    *,
};
use koushi_gpui_bridge::{
    account_key,
    protocol::{
        AppCommand, CoreCommand, CoreEvent, RoomEvent, TimelineItemId, TimelineKey, TimelineKind,
    },
    state::{
        EventNavigationSource, EventNavigationState, MissingTargetPolicy, RoomSummary,
        SessionState, ThemePreference, ThreadOpenIntent, ThreadPaneState,
    },
};

use crate::{
    Login,
    composer::{Composer, ComposerEvent},
    media::MediaCache,
    room_dialogs::RoomInfo,
    row::RowEvent,
    session::SessionView,
    settings::apply_theme,
    sidebar::{Sidebar, SidebarEvent},
    store::{Store, StoreEvent},
    timeline_view::TimelineView,
};

/// A timeline with its composer.
struct Pane {
    timeline: Entity<TimelineView>,
    composer: Entity<Composer>,
    _subscriptions: [Subscription; 2],
}

pub struct KoushiApp {
    store: Entity<Store>,
    media: Entity<MediaCache>,
    session: Entity<SessionView>,
    sidebar: Entity<Sidebar>,
    room: Option<Pane>,
    thread: Option<Pane>,
    revealed_generation: Option<u64>,
    room_to_open: Option<String>,
    thread_opening: bool,
    title: String,
    theme: Option<ThemePreference>,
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
                if let StoreEvent::Core(CoreEvent::Room(
                    RoomEvent::RoomCreated { room_id, .. }
                    | RoomEvent::RoomJoined { room_id, .. }
                    | RoomEvent::DirectMessageStarted { room_id, .. },
                )) = event
                {
                    this.room_to_open = Some(room_id.clone());
                    this.sync_panes(window, cx);
                }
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
            room_to_open: None,
            thread_opening: false,
            title: String::new(),
            theme: None,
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
        // A new room is announced before the sync that lists it, and Core only
        // opens listed rooms.
        if let Some(room_id) = self
            .room_to_open
            .take_if(|id| state.rooms.iter().any(|room| room.room_id == *id))
        {
            self.store.read(cx).bridge().select_room(room_id);
        }
        let opening = matches!(state.thread, ThreadPaneState::Opening { .. });
        if opening && !self.thread_opening {
            // What is typed while the thread loads is meant for the thread, so
            // it must not land in, and be sent from, the room's composer.
            window.blur(cx);
        }
        self.thread_opening = opening;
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
        if let EventNavigationState::Failed { generation, .. } = &state.navigation.event_navigation
            && self.revealed_generation != Some(*generation)
        {
            self.revealed_generation = Some(*generation);
            window.push_notification("That message could not be opened", cx);
        }
        let title = match self.active_room(cx) {
            Some(room) => format!("{} – Koushi GPUI", room.display_label),
            None => "Koushi GPUI".to_owned(),
        };
        if self.title != title {
            window.set_window_title(&title);
            self.title = title;
        }
        let theme = state.settings.values.appearance.theme.clone();
        if self.theme.as_ref() != Some(&theme) {
            apply_theme(theme.clone(), window, cx);
            self.theme = Some(theme);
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
                    this.open_thread(room_id, root_event_id, intent, cx);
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
                // The row opens the viewer itself.
                RowEvent::OpenImage { .. } => {}
            }
        });
        let edit_last = cx.subscribe_in(&composer, window, {
            let timeline = timeline.clone();
            move |_, composer, event, window, cx| match event {
                ComposerEvent::EditLast => {
                    let own = timeline
                        .read(cx)
                        .items()
                        .iter()
                        .rev()
                        .find(|item| item.can_edit);
                    if let Some(item) = own.cloned() {
                        composer.update(cx, |c, cx| c.edit(item, window, cx));
                    }
                }
            }
        });
        Pane {
            timeline,
            composer,
            _subscriptions: [subscription, edit_last],
        }
    }

    fn active_room<'a>(&self, cx: &'a App) -> Option<&'a RoomSummary> {
        let state = self.store.read(cx).state();
        let id = state.navigation.active_room_id.as_ref()?;
        state.rooms.iter().find(|room| room.room_id == *id)
    }

    fn room_header(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let (title, room_id) = self
            .active_room(cx)
            .map(|room| {
                (
                    SharedString::from(room.display_label.clone()),
                    room.room_id.clone(),
                )
            })
            .unwrap_or_default();
        header(cx)
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .font_semibold()
                    .child(title),
            )
            .child(
                Button::new("room-search")
                    .ghost()
                    .small()
                    .icon(IconName::Search)
                    .tooltip("Search")
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.sidebar.update(cx, |s, cx| s.open_search(window, cx));
                    })),
            )
            .child(
                Button::new("room-info")
                    .ghost()
                    .small()
                    .icon(IconName::Info)
                    .tooltip("Room details")
                    .on_click(cx.listener(move |this, _, window, cx| {
                        RoomInfo::open(this.store.clone(), room_id.clone(), window, cx);
                    })),
            )
    }

    /// The thread as Core reports it: opening takes a server round trip.
    fn thread_pane(&self, cx: &mut Context<Self>) -> Option<Div> {
        if let Some(thread) = &self.thread {
            return Some(pane(self.thread_header(cx), thread));
        }
        let state = self.store.read(cx).state().clone();
        let body = match &state.thread {
            ThreadPaneState::Opening { .. } => empty_pane(cx).child(Spinner::new()),
            ThreadPaneState::Failed {
                room_id,
                root_event_id,
                intent,
                ..
            } => {
                let (room_id, root_event_id, intent) =
                    (room_id.clone(), root_event_id.clone(), intent.clone());
                empty_pane(cx)
                    .child("The thread could not be loaded")
                    .child(
                        Button::new("retry-thread")
                            .small()
                            .outline()
                            .label("Try again")
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.open_thread(
                                    room_id.clone(),
                                    root_event_id.clone(),
                                    intent.clone(),
                                    cx,
                                );
                            })),
                    )
            }
            _ => return None,
        };
        Some(
            v_flex()
                .flex_1()
                .min_w_0()
                .h_full()
                .child(self.thread_header(cx))
                .child(body.min_h_0()),
        )
    }

    fn open_thread(
        &self,
        room_id: String,
        root_event_id: String,
        intent: ThreadOpenIntent,
        cx: &App,
    ) {
        self.store.read(cx).bridge().send(|request_id| {
            CoreCommand::App(AppCommand::OpenThread {
                request_id,
                room_id,
                root_event_id,
                intent,
            })
        });
    }

    fn thread_header(&self, cx: &mut Context<Self>) -> impl IntoElement {
        header(cx)
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .font_semibold()
                    .child("Thread"),
            )
            .child(
                Button::new("close-thread")
                    .ghost()
                    .small()
                    .icon(IconName::Close)
                    .tooltip("Close thread")
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.store.read(cx).bridge().send(|request_id| {
                            CoreCommand::App(AppCommand::CloseThread { request_id })
                        });
                    })),
            )
    }
}

fn empty_pane(cx: &App) -> Div {
    v_flex()
        .flex_1()
        .min_w_0()
        .h_full()
        .gap_3()
        .items_center()
        .justify_center()
        .text_color(cx.theme().muted_foreground)
}

fn header(cx: &App) -> Div {
    h_flex()
        .h(px(48.))
        .flex_none()
        .w_full()
        .pl_4()
        .pr_2()
        .gap_1()
        .border_b_1()
        .border_color(cx.theme().border)
}

fn pane(header: impl IntoElement, pane: &Pane) -> Div {
    v_flex()
        .flex_1()
        .min_w_0()
        .h_full()
        .child(header)
        .child(
            v_flex()
                .flex_1()
                .min_h_0()
                .w_full()
                .child(pane.timeline.clone()),
        )
        .child(pane.composer.clone())
}

impl Render for KoushiApp {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let ready = matches!(self.store.read(cx).state().session, SessionState::Ready(_));
        if !ready {
            return self.session.clone().into_any_element();
        }
        let width = window.viewport_size().width;
        let border = cx.theme().border;
        let sidebar_width = (width * 0.25).clamp(px(200.), px(280.));
        // A thread needs room beside the conversation, or it takes its place.
        let beside = width >= px(960.);
        let thread = self.thread_pane(cx);
        let (main, thread) = match (&self.room, thread) {
            (_, Some(thread)) if !beside => (thread, None),
            (Some(room), thread) => (pane(self.room_header(cx), room), thread),
            (None, thread) => (empty_pane(cx).child("Select a conversation"), thread),
        };
        h_flex()
            .size_full()
            .items_start()
            .bg(cx.theme().background)
            .text_color(cx.theme().foreground)
            .child(
                div()
                    .w(sidebar_width)
                    .flex_none()
                    .h_full()
                    .border_r_1()
                    .border_color(border)
                    .child(self.sidebar.clone()),
            )
            .child(main)
            .children(thread.map(|thread| {
                div()
                    .flex()
                    .w((width * 0.32).clamp(px(320.), px(460.)))
                    .flex_none()
                    .h_full()
                    .border_l_1()
                    .border_color(border)
                    .child(thread)
            }))
            .into_any_element()
    }
}
