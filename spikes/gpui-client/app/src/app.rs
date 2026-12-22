//! The window: session screens, or sidebar + room + thread.

use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    component::{
        ActiveTheme as _, Icon, IconName, Selectable as _, Sizable as _, StyledExt as _,
        WindowExt as _,
        button::{Button, ButtonVariants as _},
        h_flex,
        input::Escape,
        spinner::Spinner,
        v_flex,
    },
    *,
};
use koushi_gpui_bridge::{
    account_key,
    protocol::{
        AppCommand, CoreCommand, CoreEvent, RoomCommand, RoomEvent, TimelineItemId, TimelineKey,
        TimelineKind,
    },
    state::{
        EventNavigationSource, EventNavigationState, MissingTargetPolicy, NativeNotificationTarget,
        RoomSummary, SessionState, ThemePreference, ThreadOpenIntent, ThreadPaneState,
    },
};

use crate::{
    Login,
    composer::{Composer, ComposerEvent, DismissRequested, Format},
    i18n,
    media::MediaCache,
    panels::Panel,
    row::RowEvent,
    session::SessionView,
    settings::{SettingsDialog, apply_theme, zoom_in, zoom_out, zoom_reset},
    shortcuts::{Command, Target},
    sidebar::{Sidebar, SidebarEvent},
    store::{Store, StoreEvent},
    timeline_view::TimelineView,
};

/// A timeline with its composer.
struct Pane {
    timeline: Entity<TimelineView>,
    composer: Entity<Composer>,
    _subscriptions: [Subscription; 3],
}

/// The areas F6 moves between.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Landmark {
    Sidebar,
    Timeline { thread: bool },
    Composer { thread: bool },
}

/// Rooms visited, for Back and Forward.
#[derive(Default)]
struct History {
    rooms: Vec<String>,
    at: usize,
    /// A room that Back or Forward asked for; reaching it is not a new visit.
    pending: Option<String>,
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
    sidebar_focus: FocusHandle,
    sidebar_visible: bool,
    history: History,
    visited: Option<String>,
    last_thread: Option<(String, String)>,
    panel: Option<(Panel, AnyView)>,
    /// The thread the panel replaced is still closing in Core.
    panel_pending: bool,
    /// Composer hints of the room and the thread.
    placeholders: [SharedString; 2],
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
        cx.set_global(Target {
            window: window.window_handle(),
            app: cx.weak_entity(),
        });
        let weak = cx.weak_entity();
        let keys = cx.intercept_keystrokes(move |event, window, cx| {
            let handled = weak
                .update(cx, |this, cx| {
                    this.on_keystroke(&event.keystroke, window, cx)
                })
                .unwrap_or(false);
            if handled {
                cx.stop_propagation();
            }
        });
        crate::verification::init(store.clone(), window, cx);
        let subscriptions = vec![
            keys,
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
            sidebar_focus: cx.focus_handle(),
            sidebar_visible: true,
            history: History::default(),
            visited: None,
            last_thread: None,
            panel: None,
            panel_pending: false,
            placeholders: Default::default(),
            _subscriptions: subscriptions,
        }
    }

    /// Core decides which room, anchor and thread are open; the panes follow it.
    fn sync_panes(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let state = self.store.read(cx).state().clone();
        let account = account_key(&state);
        self.record_visit(state.navigation.active_room_id.clone());
        if i18n::set_locale(&state.settings.values.locale) {
            crate::shortcuts::refresh_menus(cx);
            window.refresh();
        }
        let closed = matches!(state.thread, ThreadPaneState::Closed);
        if closed {
            self.panel_pending = false;
        }
        let stale = match &self.panel {
            Some((panel, _)) => {
                !(closed || self.panel_pending)
                    || panel.room_id().is_some_and(|room| {
                        state.navigation.active_room_id.as_deref() != Some(room)
                    })
            }
            None => false,
        };
        if stale {
            self.panel = None;
        }
        if let ThreadPaneState::Open {
            room_id,
            root_event_id,
            ..
        } = &state.thread
        {
            self.last_thread = Some((room_id.clone(), root_event_id.clone()));
        }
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
        self.sync_placeholders(window, cx);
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
            crate::settings::reapply_zoom(cx);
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

    fn placeholder(&self, in_thread: bool, cx: &App) -> SharedString {
        if in_thread {
            return i18n::t("timeline.replyInThread");
        }
        let name = self.active_room(cx).map(|room| room.display_label.clone());
        i18n::tf(
            "composer.placeholder",
            &[("roomName", &name.unwrap_or_default())],
        )
    }

    /// The room's name and the language arrive, and change, after the pane.
    fn sync_placeholders(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let texts = [self.placeholder(false, cx), self.placeholder(true, cx)];
        if self.placeholders == texts {
            return;
        }
        for (pane, text) in [&self.room, &self.thread].into_iter().zip(&texts) {
            if let Some(pane) = pane {
                let input = pane.composer.read(cx).input_state().clone();
                input.update(cx, |input, cx| {
                    input.set_placeholder(text.clone(), window, cx)
                });
            }
        }
        self.placeholders = texts;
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
        let placeholder = self.placeholder(in_thread, cx);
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
                let composer = cx.new(|cx| Composer::new(store, target, placeholder, window, cx));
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
        let dismiss = cx.subscribe(&composer, |this, _, _: &DismissRequested, cx| {
            if this.panel.is_some() {
                this.close_panel(cx);
            } else {
                this.close_thread(cx);
            }
        });
        Pane {
            timeline,
            composer,
            _subscriptions: [subscription, edit_last, dismiss],
        }
    }

    fn record_visit(&mut self, active: Option<String>) {
        if active == self.visited {
            return;
        }
        self.visited = active.clone();
        let Some(room) = active else { return };
        let history = &mut self.history;
        if history.pending.as_deref() == Some(room.as_str()) {
            history.pending = None;
            return;
        }
        if !history.rooms.is_empty() {
            history.rooms.truncate(history.at + 1);
        }
        if history.rooms.last() != Some(&room) {
            history.rooms.push(room);
        }
        history.at = history.rooms.len() - 1;
    }

    fn visit(&mut self, back: bool, cx: &mut Context<Self>) {
        let history = &mut self.history;
        let at = if back {
            history.at.checked_sub(1)
        } else {
            Some(history.at + 1).filter(|at| *at < history.rooms.len())
        };
        let Some(at) = at else { return };
        history.at = at;
        let room = history.rooms[at].clone();
        history.pending = Some(room.clone());
        self.store.read(cx).bridge().select_room(room);
    }

    fn close_thread(&self, cx: &App) {
        self.store
            .read(cx)
            .bridge()
            .send(|request_id| CoreCommand::App(AppCommand::CloseThread { request_id }));
    }

    /// A panel and a thread share the column; the later one wins.
    pub fn open_panel(&mut self, panel: Panel, window: &mut Window, cx: &mut Context<Self>) {
        if self.thread_shown(cx) {
            self.close_thread(cx);
        }
        let view = panel.build(self.store.clone(), window, cx);
        self.panel_pending = self.thread_shown(cx);
        self.panel = Some((panel, view));
        // The panel may cover the composer that has the keyboard.
        window.blur(cx);
        cx.notify();
    }

    pub fn close_panel(&mut self, cx: &mut Context<Self>) {
        self.panel = None;
        cx.notify();
    }

    fn panel_pane(&self, cx: &mut Context<Self>) -> Option<Div> {
        let (panel, view) = self.panel.as_ref()?;
        Some(
            v_flex()
                .on_action(cx.listener(|this, _: &Escape, _, cx| this.close_panel(cx)))
                .flex_1()
                .min_w_0()
                .h_full()
                .child(
                    header(cx)
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .font_semibold()
                                .child(panel.title()),
                        )
                        .child(
                            Button::new("close-panel")
                                .ghost()
                                .small()
                                .icon(IconName::Close)
                                .on_click(cx.listener(|this, _, _, cx| this.close_panel(cx))),
                        ),
                )
                .child(v_flex().flex_1().min_h_0().w_full().child(view.clone())),
        )
    }

    /// The message box of the open room.
    pub fn room_composer(&self) -> Option<&Entity<Composer>> {
        self.room.as_ref().map(|pane| &pane.composer)
    }

    pub fn panel_open(&self) -> bool {
        self.panel.is_some()
    }

    fn thread_shown(&self, cx: &App) -> bool {
        self.thread.is_some()
            || matches!(
                self.store.read(cx).state().thread,
                ThreadPaneState::Opening { .. } | ThreadPaneState::Failed { .. }
            )
    }

    fn dialog_open(&self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        window.has_active_dialog(cx) || window.has_active_sheet(cx)
    }

    fn composing(&self, cx: &App) -> bool {
        [&self.room, &self.thread]
            .into_iter()
            .flatten()
            .any(|pane| pane.composer.read(cx).is_composing(cx))
    }

    /// A thread replaces the room when there is no space beside it.
    fn thread_is_main(&self, window: &Window) -> bool {
        self.thread.is_some()
            && window.viewport_size().width < px(960.) * (window.rem_size() / px(16.))
    }

    /// The pane the keyboard is in; the room's when it is in neither.
    fn active_pane(&self, window: &Window, cx: &App) -> Option<&Pane> {
        if let Some(thread) = &self.thread {
            let inside = thread.composer.read(cx).input_focused(window, cx)
                || thread
                    .timeline
                    .read(cx)
                    .focus_handle()
                    .contains_focused(window, cx);
            if inside || self.thread_is_main(window) {
                return Some(thread);
            }
        }
        self.room.as_ref().or(self.thread.as_ref())
    }

    fn focused_composer(&self, window: &Window, cx: &App) -> Option<Entity<Composer>> {
        [&self.room, &self.thread]
            .into_iter()
            .flatten()
            .find(|pane| pane.composer.read(cx).input_focused(window, cx))
            .map(|pane| pane.composer.clone())
    }

    /// Keys that no widget owns: an Escape that closes the thread, and a
    /// character typed with nothing to receive it. True when handled.
    fn on_keystroke(
        &mut self,
        keystroke: &Keystroke,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if !matches!(self.store.read(cx).state().session, SessionState::Ready(_))
            || self.dialog_open(window, cx)
            || self.composing(cx)
        {
            return false;
        }
        let m = &keystroke.modifiers;
        let in_composer = [&self.room, &self.thread]
            .into_iter()
            .flatten()
            .any(|pane| pane.composer.read(cx).input_focused(window, cx));
        // Any other field keeps its keys too: they may be part of an IME
        // composition, and its text must never end up in a message. An Escape
        // it has no use for comes back through `panel_pane`.
        if in_composer || window.has_focused_input(cx) {
            return false;
        }
        if keystroke.key == "escape" && !(m.shift || m.control || m.alt || m.platform) {
            if self.panel.is_some() {
                self.close_panel(cx);
                return true;
            }
            if !self.thread_shown(cx) {
                return false;
            }
            self.close_thread(cx);
            return true;
        }
        let Some(text) = keystroke.key_char.as_deref() else {
            return false;
        };
        let focused = window.focused(cx).is_some();
        let printable =
            text.chars().next().is_some_and(|c| !c.is_control()) && !(text == " " && focused);
        if !printable
            || m.control
            || m.platform
            || m.alt
            || m.function
            || matches!(
                self.store.read(cx).state().thread,
                ThreadPaneState::Opening { .. }
            )
        {
            return false;
        }
        let Some(composer) = self
            .active_pane(window, cx)
            .map(|pane| pane.composer.clone())
        else {
            return false;
        };
        let text = text.to_owned();
        composer.update(cx, |composer, cx| composer.type_text(&text, window, cx));
        true
    }

    fn landmarks(&self, window: &Window) -> Vec<Landmark> {
        let mut out = Vec::new();
        if self.sidebar_visible {
            out.push(Landmark::Sidebar);
        }
        if self.room.is_some() && !self.thread_is_main(window) {
            out.push(Landmark::Timeline { thread: false });
            out.push(Landmark::Composer { thread: false });
        }
        if self.thread.is_some() {
            out.push(Landmark::Timeline { thread: true });
            out.push(Landmark::Composer { thread: true });
        }
        out
    }

    fn move_landmark(&mut self, step: isize, window: &mut Window, cx: &mut Context<Self>) {
        let landmarks = self.landmarks(window);
        if landmarks.is_empty() {
            return;
        }
        let pane = |thread: bool| if thread { &self.thread } else { &self.room };
        let inside = |landmark: &Landmark, window: &Window| match *landmark {
            Landmark::Sidebar => self.sidebar_focus.contains_focused(window, cx),
            Landmark::Timeline { thread } => pane(thread).as_ref().is_some_and(|p| {
                p.timeline
                    .read(cx)
                    .focus_handle()
                    .contains_focused(window, cx)
            }),
            Landmark::Composer { thread } => pane(thread)
                .as_ref()
                .is_some_and(|p| p.composer.read(cx).input_focused(window, cx)),
        };
        let count = landmarks.len() as isize;
        let next = match landmarks.iter().position(|l| inside(l, window)) {
            Some(at) => (at as isize + step).rem_euclid(count) as usize,
            None if step > 0 => 0,
            None => landmarks.len() - 1,
        };
        match landmarks[next] {
            Landmark::Sidebar => {
                let handle = self.sidebar.read(cx).focus_handle().clone();
                window.focus(&handle, cx);
            }
            Landmark::Timeline { thread } => {
                let handle = pane(thread)
                    .as_ref()
                    .map(|p| p.timeline.read(cx).focus_handle().clone());
                if let Some(handle) = handle {
                    window.focus(&handle, cx);
                }
            }
            Landmark::Composer { thread } => {
                if let Some(p) = pane(thread) {
                    let composer = p.composer.clone();
                    composer.update(cx, |c, cx| c.focus(window, cx));
                }
            }
        }
    }

    /// Carries out a shortcut; Window-scoped ones wait while a dialog is open.
    pub fn run_command(&mut self, command: Command, window: &mut Window, cx: &mut Context<Self>) {
        let app_level = matches!(
            command,
            Command::OpenSettings
                | Command::ZoomIn
                | Command::ZoomOut
                | Command::ResetZoom
                | Command::ToggleFullscreen
                | Command::Quit
        );
        let ready = matches!(self.store.read(cx).state().session, SessionState::Ready(_));
        if !app_level && (!ready || self.dialog_open(window, cx) || self.composing(cx)) {
            return;
        }
        match command {
            Command::Quit => cx.quit(),
            Command::OpenSettings => {
                if ready {
                    window.close_all_dialogs(cx);
                    SettingsDialog::open(self.store.clone(), window, cx);
                }
            }
            Command::ZoomIn => zoom_in(cx),
            Command::ZoomOut => zoom_out(cx),
            Command::ResetZoom => zoom_reset(cx),
            Command::ToggleFullscreen => window.toggle_fullscreen(),
            Command::SearchInRoom | Command::FilterRooms => {
                self.sidebar.update(cx, |s, cx| s.open_search(window, cx));
            }
            Command::PreviousRoom => self.sidebar.update(cx, |s, cx| s.step_room(-1, false, cx)),
            Command::NextRoom => self.sidebar.update(cx, |s, cx| s.step_room(1, false, cx)),
            Command::PreviousUnreadRoom => {
                self.sidebar.update(cx, |s, cx| s.step_room(-1, true, cx))
            }
            Command::NextUnreadRoom => self.sidebar.update(cx, |s, cx| s.step_room(1, true, cx)),
            Command::VisitedBack => self.visit(true, cx),
            Command::VisitedForward => self.visit(false, cx),
            Command::GoHome => {
                self.store.read(cx).bridge().send(|request_id| {
                    CoreCommand::Room(RoomCommand::SelectSpace {
                        request_id,
                        space_id: None,
                    })
                });
            }
            Command::PageUp | Command::PageDown => {
                let pages = if command == Command::PageUp {
                    -0.9
                } else {
                    0.9
                };
                if let Some(pane) = self.active_pane(window, cx) {
                    pane.timeline.clone().update(cx, |t, cx| t.page(pages, cx));
                }
            }
            Command::JumpToOldestUnread => {
                if let Some(pane) = self.active_pane(window, cx) {
                    pane.timeline
                        .clone()
                        .update(cx, |t, cx| t.jump_to_oldest_unread(cx));
                }
            }
            Command::JumpToFirstMessage => {
                if let Some(pane) = self.active_pane(window, cx) {
                    pane.timeline
                        .clone()
                        .update(cx, |t, cx| t.jump_to_first(cx));
                }
            }
            Command::JumpToLatestMessage => {
                if let Some(pane) = self.active_pane(window, cx) {
                    pane.timeline
                        .clone()
                        .update(cx, |t, cx| t.jump_to_latest(cx));
                }
            }
            Command::ToggleRightPanel => {
                if self.panel.is_some() {
                    self.close_panel(cx);
                } else if self.thread_shown(cx) {
                    self.close_thread(cx);
                } else if let Some((room_id, root_event_id)) = self.last_thread.clone() {
                    self.open_thread(room_id, root_event_id, ThreadOpenIntent::ExistingThread, cx);
                }
            }
            Command::ToggleSpacePanel => {
                self.sidebar_visible = !self.sidebar_visible;
                if !self.sidebar_visible && self.sidebar_focus.contains_focused(window, cx) {
                    if let Some(pane) = self.active_pane(window, cx) {
                        pane.composer
                            .clone()
                            .update(cx, |c, cx| c.focus(window, cx));
                    }
                }
                cx.notify();
            }
            Command::UploadFile => {
                if let Some(pane) = self.active_pane(window, cx) {
                    pane.composer
                        .clone()
                        .update(cx, |c, cx| c.attach(window, cx));
                }
            }
            Command::RoomListPrevious => self.sidebar.update(cx, |s, cx| s.move_cursor(-1, cx)),
            Command::RoomListNext => self.sidebar.update(cx, |s, cx| s.move_cursor(1, cx)),
            Command::RoomListOpen => self.sidebar.update(cx, |s, cx| s.activate_cursor(cx)),
            Command::RoomListCollapse => self
                .sidebar
                .update(cx, |s, cx| s.set_cursor_section_collapsed(true, cx)),
            Command::RoomListExpand => self
                .sidebar
                .update(cx, |s, cx| s.set_cursor_section_collapsed(false, cx)),
            // The input is not focused while its preview covers it.
            Command::TogglePreview => {
                if let Some(pane) = self.active_pane(window, cx) {
                    pane.composer
                        .clone()
                        .update(cx, |c, cx| c.toggle_preview(window, cx));
                }
            }
            Command::NextLandmark => self.move_landmark(1, window, cx),
            Command::PreviousLandmark => self.move_landmark(-1, window, cx),
            Command::FormatBold
            | Command::FormatItalic
            | Command::FormatLink
            | Command::FormatCode
            | Command::FormatQuote => {
                let format = match command {
                    Command::FormatBold => Format::Bold,
                    Command::FormatItalic => Format::Italic,
                    Command::FormatLink => Format::Link,
                    Command::FormatCode => Format::Code,
                    _ => Format::Quote,
                };
                if let Some(composer) = self.focused_composer(window, cx) {
                    composer.update(cx, |c, cx| c.format(format, window, cx));
                }
            }
        }
    }

    /// Opens what a banner announced.
    pub fn open_notified(
        &mut self,
        target: NativeNotificationTarget,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let room_id = target.room_id;
        match target.event_id {
            Some(event_id) => crate::panels::ui::jump(
                &self.store,
                room_id.clone(),
                event_id,
                EventNavigationSource::Notification,
                window,
                cx,
            ),
            None => {
                self.store.read(cx).bridge().select_room(room_id.clone());
            }
        }
        if let Some(root) = target.thread_root_event_id {
            self.open_thread(room_id, root, ThreadOpenIntent::ExistingThread, cx);
        }
    }

    /// What the title bar offers for this account, once it is signed in.
    pub fn title_tools(&mut self, cx: &mut Context<Self>) -> Option<AnyElement> {
        if !matches!(self.store.read(cx).state().session, SessionState::Ready(_)) {
            return None;
        }
        let store = self.store.clone();
        Some(
            h_flex()
                .flex_1()
                .min_w_0()
                .gap_2()
                .justify_end()
                .child(
                    Button::new("title-search")
                        .outline()
                        .flex_1()
                        .max_w(px(420.))
                        .h(px(30.))
                        .justify_start()
                        .icon(IconName::Search)
                        .label(i18n::t("workspace.search"))
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.sidebar.update(cx, |s, cx| s.open_search(window, cx));
                        })),
                )
                .child(
                    Button::new("title-settings")
                        .ghost()
                        .small()
                        .icon(IconName::Settings)
                        .tooltip(i18n::t("settings.appSettings"))
                        .on_click(move |_, window, cx| {
                            SettingsDialog::open(store.clone(), window, cx);
                        }),
                )
                .into_any_element(),
        )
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
                    .tooltip(i18n::t("panel.search"))
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.sidebar.update(cx, |s, cx| s.open_search(window, cx));
                    })),
            )
            .children(
                [
                    (
                        "room-threads",
                        "icons/message-square-text.svg",
                        Panel::Threads {
                            room_id: room_id.clone(),
                        },
                    ),
                    (
                        "room-pinned",
                        "icons/pin.svg",
                        Panel::Pinned {
                            room_id: room_id.clone(),
                        },
                    ),
                    (
                        "room-files",
                        "icons/paperclip.svg",
                        Panel::Files {
                            room_id: room_id.clone(),
                        },
                    ),
                    (
                        "room-people",
                        "icons/users.svg",
                        Panel::People {
                            room_id: room_id.clone(),
                        },
                    ),
                    ("room-info", "icons/info.svg", Panel::RoomInfo { room_id }),
                ]
                .map(|(id, icon, panel)| {
                    let shown = self.panel.as_ref().is_some_and(|(open, _)| *open == panel);
                    Button::new(id)
                        .ghost()
                        .small()
                        .icon(Icon::empty().path(icon))
                        .tooltip(panel.title())
                        .selected(shown)
                        .on_click(cx.listener(move |this, _, window, cx| {
                            if shown {
                                this.close_panel(cx);
                            } else {
                                this.open_panel(panel.clone(), window, cx);
                            }
                        }))
                }),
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
                            .label(i18n::t("activity.retryResolution"))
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
                    .child(i18n::t("panel.thread")),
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
        .h(rems(3.))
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
        // Columns keep their proportion to the text when it is zoomed.
        let scale = window.rem_size() / px(16.);
        let sidebar_width = (width * 0.25 * scale)
            .clamp(px(200.) * scale, px(280.) * scale)
            .min(width * 0.45);
        // A thread needs room beside the conversation, or it takes its place.
        let beside = width >= px(960.) * (window.rem_size() / px(16.));
        let thread = self.panel_pane(cx).or_else(|| self.thread_pane(cx));
        let (main, thread) = match (&self.room, thread) {
            (_, Some(thread)) if !beside => (thread, None),
            (Some(room), thread) => (pane(self.room_header(cx), room), thread),
            (None, thread) => (empty_pane(cx).child(i18n::t("room.noRoomSelected")), thread),
        };
        h_flex()
            .size_full()
            .items_start()
            .bg(cx.theme().background)
            .text_color(cx.theme().foreground)
            .when(self.sidebar_visible, |this| {
                this.child(
                    div()
                        .id("sidebar-region")
                        .track_focus(&self.sidebar_focus)
                        .w(sidebar_width)
                        .flex_none()
                        .h_full()
                        .border_r_1()
                        .border_color(border)
                        .child(self.sidebar.clone()),
                )
            })
            .child(main)
            .children(thread.map(|thread| {
                div()
                    .flex()
                    .w((width * 0.32).clamp(px(320.) * scale, px(460.) * scale))
                    .flex_none()
                    .h_full()
                    .border_l_1()
                    .border_color(border)
                    .child(thread)
            }))
            .into_any_element()
    }
}
