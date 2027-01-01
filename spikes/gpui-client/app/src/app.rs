//! The window: session screens, or sidebar + room + thread.

use gpui_kit::base::TestTextExt as _;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    component::{
        ActiveTheme as _, Icon, IconName, Selectable as _, Sizable as _, Size, StyledExt as _,
        WindowExt as _,
        button::{Button, ButtonVariants as _},
        h_flex,
        input::Escape,
        menu::{DropdownMenu as _, PopupMenuItem},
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
        AppState, EventNavigationSource, EventNavigationState, MissingTargetPolicy,
        NativeNotificationTarget, OperationFailureKind, RoomListItem, RoomSummary, SessionState,
        ThemePreference, ThreadOpenIntent, ThreadPaneState, compose_sidebar_for_state,
    },
};

use crate::{
    Login,
    access::Access,
    avatar,
    composer::{Composer, ComposerEvent, DismissRequested, Format},
    i18n,
    key_question::KeyQuestion,
    layout,
    media::MediaCache,
    panels::{Panel, activity::ActivityView, ui::Close},
    rail,
    row::RowEvent,
    session::SessionView,
    settings::{SettingsDialog, apply_theme, zoom_in, zoom_out, zoom_reset},
    shortcuts::{Command, Target},
    sidebar::{Sidebar, SidebarEvent},
    store::{Store, StoreEvent},
    theme,
    timeline_view::TimelineView,
};

/// What the main pane shows. Activity and saved messages are made when they
/// are chosen and dropped when it is left, which tells Core they closed.
enum MainView {
    Room,
    Activity(AnyView),
    Invites(AnyView),
    Explore(AnyView),
}

/// Where the title bar's search looks.
#[derive(Clone, Copy, PartialEq, Eq)]
enum SearchScope {
    Room,
    Space,
    All,
}

const DEFAULT_SIDEBAR: f32 = 318.;
const MIN_SIDEBAR: f32 = 260.;
const MAX_SIDEBAR: f32 = 440.;
const DEFAULT_RIGHT: f32 = 390.;
const MIN_RIGHT: f32 = 320.;
const MAX_RIGHT: f32 = 680.;

/// The column whose edge is being dragged.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Edge {
    Sidebar,
    Right,
}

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
    key_question: Entity<KeyQuestion>,
    own_sessions: Entity<crate::session::own_sessions::OwnSessionsAlert>,
    sidebar: Entity<Sidebar>,
    room: Option<Pane>,
    thread: Option<Pane>,
    revealed_generation: Option<u64>,
    room_to_open: Option<String>,
    thread_opening: bool,
    title: String,
    theme: Option<ThemePreference>,
    font: Option<koushi_gpui_bridge::state::FontPreference>,
    sidebar_focus: FocusHandle,
    sidebar_visible: bool,
    history: History,
    visited: Option<String>,
    last_thread: Option<(String, String)>,
    panel: Option<(Panel, AnyView)>,
    /// The thread the panel replaced is still closing in Core.
    panel_pending: bool,
    /// The room and the space the panel currently stands beside. A menu can
    /// open the panel of another room; it stays until the user goes elsewhere,
    /// and advances when a wide-window move keeps the panel open.
    panel_beside: (Option<String>, Option<String>),
    /// Composer hints of the room and the thread.
    placeholders: [SharedString; 2],
    main_view: MainView,
    /// A quote from the document viewer, waiting for its thread to open.
    pending_quote: Option<(String, String)>,
    /// The signed-in state the menu bar was built for.
    menus_ready: Option<bool>,
    search_scope: SearchScope,
    sidebar_width: f32,
    right_width: f32,
    rail_scroll: ScrollHandle,
    /// The pointer's x and the width when an edge was grabbed.
    resizing: Option<(Edge, Pixels, f32)>,
    saving: Option<Task<()>>,
    _subscriptions: Vec<Subscription>,
}

/// The mark a formatting shortcut sets.
fn format_of(command: Command) -> Option<Format> {
    Some(match command {
        Command::FormatBold => Format::Bold,
        Command::FormatItalic => Format::Italic,
        Command::FormatLink => Format::Link,
        Command::FormatCode => Format::Code,
        Command::FormatQuote => Format::Quote,
        _ => return None,
    })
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
        let key_question = cx.new(|cx| KeyQuestion::new(store.clone(), cx));
        let own_sessions =
            cx.new(|cx| crate::session::own_sessions::OwnSessionsAlert::new(store.clone(), cx));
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
        let app = cx.weak_entity();
        crate::panels::document::set_quote_handler(cx, move |quote, window, cx| {
            let _ = app.update(cx, |this, cx| this.quote_reply(quote, window, cx));
        });
        let remembered = layout::saved(cx);
        let subscriptions = vec![
            keys,
            cx.observe_window_bounds(window, |this, window, cx| {
                let window = layout::Geometry::of(window.window_bounds());
                this.remember(cx, |layout| layout.window = Some(window));
            }),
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
                    let _ = action;
                    window.push_notification(crate::failure::failure_text(failure), cx);
                }
            }),
            cx.subscribe_in(&sidebar, window, |this, _, event, window, cx| match event {
                SidebarEvent::OpenRoom(room_id) => {
                    this.return_to_room(window, cx);
                    this.store.read(cx).bridge().select_room(room_id.clone());
                }
                SidebarEvent::OpenActivity => this.toggle_activity(window, cx),
                SidebarEvent::OpenInvites => this.toggle_invites(cx),
                SidebarEvent::OpenExplore => this.toggle_explore(window, cx),
                SidebarEvent::OpenSearch | SidebarEvent::OpenSettings => {}
            }),
        ];
        Self {
            store,
            media,
            session,
            key_question,
            own_sessions,
            sidebar,
            room: None,
            thread: None,
            revealed_generation: None,
            room_to_open: None,
            thread_opening: false,
            title: String::new(),
            theme: None,
            font: None,
            sidebar_focus: cx.focus_handle(),
            sidebar_visible: true,
            history: History::default(),
            visited: None,
            last_thread: None,
            panel: None,
            panel_pending: false,
            panel_beside: (None, None),
            placeholders: Default::default(),
            main_view: MainView::Room,
            pending_quote: None,
            menus_ready: None,
            search_scope: SearchScope::Room,
            sidebar_width: remembered
                .sidebar
                .map_or(DEFAULT_SIDEBAR, |w| w.clamp(MIN_SIDEBAR, MAX_SIDEBAR)),
            right_width: remembered
                .right
                .map_or(DEFAULT_RIGHT, |w| w.clamp(MIN_RIGHT, MAX_RIGHT)),
            rail_scroll: ScrollHandle::new(),
            resizing: None,
            saving: None,
            _subscriptions: subscriptions,
        }
    }

    /// Writes the layout soon; a drag or a resize makes many changes.
    fn remember(&mut self, cx: &mut Context<Self>, change: impl FnOnce(&mut layout::Layout)) {
        if !layout::note(cx, change) {
            return;
        }
        self.saving = Some(cx.spawn(async move |_, cx| {
            cx.background_executor()
                .timer(std::time::Duration::from_millis(400))
                .await;
            cx.update(|cx| layout::write(cx));
        }));
    }

    /// Whether the rooms are on show rather than a screen of the sign-in.
    fn usable(&self, cx: &App) -> bool {
        let state = self.store.read(cx).state();
        matches!(state.session, SessionState::Ready(_)) && !self.session.read(cx).covers(state)
    }

    /// Core decides which room, anchor and thread are open; the panes follow it.
    fn sync_panes(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let state = self.store.read(cx).state().clone();
        let account = account_key(&state);
        if self.visited != state.navigation.active_room_id {
            self.show_room_view(cx);
        }
        self.record_visit(state.navigation.active_room_id.clone());
        let ready = self.usable(cx);
        let relabelled = i18n::set_locale(&state.settings.values.locale);
        if relabelled || self.menus_ready != Some(ready) {
            self.menus_ready = Some(ready);
            crate::shortcuts::refresh_menus(ready, cx);
        }
        if relabelled {
            window.refresh();
        }
        let closed = matches!(state.thread, ThreadPaneState::Closed);
        if closed {
            self.panel_pending = false;
        }
        let stale = match &self.panel {
            Some((panel, _)) => {
                !(closed || self.panel_pending)
                    || panel.is_stale_after_move(
                        self.panel_beside.0.as_deref(),
                        self.panel_beside.1.as_deref(),
                        state.navigation.active_room_id.as_deref(),
                        state.navigation.active_space_id.as_deref(),
                        crate::panels::ui::narrow(window),
                    )
            }
            None => false,
        };
        if stale {
            self.clear_panel(cx);
        } else if self.panel.is_some() {
            self.panel_beside = (
                state.navigation.active_room_id.clone(),
                state.navigation.active_space_id.clone(),
            );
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
            self.show_room_view(cx);
            if let Some(pane) = &self.room {
                pane.timeline
                    .update(cx, |timeline, cx| timeline.reveal(event_id, cx));
            }
        }
        if let EventNavigationState::Failed { generation, .. } = &state.navigation.event_navigation
            && self.revealed_generation != Some(*generation)
        {
            self.revealed_generation = Some(*generation);
            window.push_notification(i18n::t("timeline.openFailed"), cx);
        }
        self.sync_placeholders(window, cx);
        self.apply_pending_quote(window, cx);
        let title = match self.active_room(cx) {
            Some(room) => format!("{} – {}", room.display_label, crate::NAME),
            None => crate::NAME.to_owned(),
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
        let font = state.settings.values.typography.font.clone();
        if self.font.as_ref() != Some(&font) {
            crate::settings::apply_typography(&font, cx);
            self.font = Some(font);
        }
        cx.notify();
    }

    /// Opens the thread of a document's message and puts the quote in its composer.
    fn quote_reply(
        &mut self,
        quote: crate::panels::document::QuoteReply,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let root = quote
            .thread_root_event_id
            .clone()
            .unwrap_or(quote.file_event_id.clone());
        let known = self.room.as_ref().is_some_and(|pane| {
            pane.timeline.read(cx).items().iter().any(|item| {
                item.thread_summary.is_some()
                    && matches!(&item.id, TimelineItemId::Event { event_id } if *event_id == root)
            })
        });
        let intent = if known || quote.thread_root_event_id.is_some() {
            ThreadOpenIntent::ExistingThread
        } else {
            ThreadOpenIntent::NewThreadDraft
        };
        self.pending_quote = Some((root.clone(), quote.text));
        self.open_thread(quote.room_id, root, intent, cx);
        self.sync_panes(window, cx);
    }

    fn apply_pending_quote(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some((root, text)) = self.pending_quote.clone() else {
            return;
        };
        let Some(pane) = &self.thread else { return };
        let TimelineKind::Thread { root_event_id, .. } = &pane.timeline.read(cx).key().kind else {
            return;
        };
        if *root_event_id != root {
            return;
        }
        self.pending_quote = None;
        let composer = pane.composer.clone();
        composer.update(cx, |composer, cx| {
            let existing = composer.text(cx);
            let text = if existing.trim().is_empty() {
                text
            } else {
                format!("\n\n{text}")
            };
            composer.type_text(&text, window, cx);
            composer.focus(window, cx);
        });
    }

    /// Back to the room, dropping any full-pane view.
    pub(crate) fn show_room_view(&mut self, cx: &mut Context<Self>) {
        if matches!(self.main_view, MainView::Room) {
            return;
        }
        self.main_view = MainView::Room;
        self.sidebar
            .update(cx, |s, cx| s.set_activity_open(false, cx));
        cx.notify();
    }

    /// Back to the room view after choosing Home, a space, or a room: drops
    /// any full-pane view and closes a panel that does not belong to a room
    /// (or any panel when it covers the conversation).
    pub(crate) fn return_to_room(&mut self, window: &Window, cx: &mut Context<Self>) {
        self.show_room_view(cx);
        if self
            .panel
            .as_ref()
            .is_some_and(|(panel, _)| panel.closes_on_select(crate::panels::ui::narrow(window)))
        {
            self.close_panel(cx);
        }
    }

    pub(crate) fn saved_open(&self) -> bool {
        matches!(self.panel, Some((Panel::Saved, _)))
    }

    fn toggle_invites(&mut self, cx: &mut Context<Self>) {
        if matches!(self.main_view, MainView::Invites(_)) {
            return self.show_room_view(cx);
        }
        self.clear_panel(cx);
        let view = cx.new(|cx| crate::invites_view::InvitesView::new(self.store.clone(), cx));
        cx.subscribe(&view, |this, _, _: &Close, cx| this.show_room_view(cx))
            .detach();
        self.main_view = MainView::Invites(view.into());
        self.sidebar
            .update(cx, |s, cx| s.set_activity_open(false, cx));
        cx.notify();
    }

    fn toggle_explore(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if matches!(self.main_view, MainView::Explore(_)) {
            return self.show_room_view(cx);
        }
        self.show_explore(false, window, cx);
    }

    /// The room directory; `address_first` starts in the address field.
    pub(crate) fn show_explore(
        &mut self,
        address_first: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.clear_panel(cx);
        let view = crate::explore::view(self.store.clone(), address_first, window, cx);
        cx.subscribe(&view, |this, _, _: &Close, cx| this.show_room_view(cx))
            .detach();
        self.main_view = MainView::Explore(view.into());
        self.sidebar
            .update(cx, |s, cx| s.set_activity_open(false, cx));
        cx.notify();
    }

    fn toggle_activity(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if matches!(self.main_view, MainView::Activity(_)) {
            return self.show_room_view(cx);
        }
        self.clear_panel(cx);
        let view = cx.new(|cx| ActivityView::new(self.store.clone(), window, cx));
        cx.subscribe(&view, |this, _, _: &Close, cx| this.show_room_view(cx))
            .detach();
        self.main_view = MainView::Activity(view.into());
        self.sidebar
            .update(cx, |s, cx| s.set_activity_open(true, cx));
        cx.notify();
    }

    /// Saved messages live in the right panel, as shipped.
    pub(crate) fn toggle_saved(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.saved_open() {
            self.clear_panel(cx);
            cx.notify();
            return;
        }
        self.open_panel(Panel::Saved, window, cx);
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
                let input = pane.composer.read(cx).field().read(cx).input().clone();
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
                RowEvent::OpenDocument {
                    room_id,
                    event_id,
                    filename,
                    thread_root_event_id,
                } => this.open_panel(
                    Panel::Document {
                        room_id: room_id.clone(),
                        event_id: event_id.clone(),
                        filename: filename.clone(),
                        thread_root_event_id: thread_root_event_id.clone(),
                    },
                    window,
                    cx,
                ),
                RowEvent::OpenDocumentDiff {
                    room_id,
                    filename,
                    previous_event_id,
                    previous_version,
                    current_event_id,
                    current_version,
                } => this.open_panel(
                    Panel::DocumentDiff {
                        room_id: room_id.clone(),
                        filename: filename.clone(),
                        previous_event_id: previous_event_id.clone(),
                        previous_version: *previous_version,
                        current_event_id: current_event_id.clone(),
                        current_version: *current_version,
                    },
                    window,
                    cx,
                ),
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

    fn visit(&mut self, back: bool, window: &Window, cx: &mut Context<Self>) {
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
        self.return_to_room(window, cx);
        self.store.read(cx).bridge().select_room(room);
    }

    fn close_thread(&self, cx: &App) {
        self.store
            .read(cx)
            .bridge()
            .send(|request_id| CoreCommand::App(AppCommand::CloseThread { request_id }));
    }

    fn clear_panel(&mut self, cx: &mut Context<Self>) {
        if let Some((_, view)) = self.panel.take()
            && let Ok(info) = view.downcast::<crate::panels::room_info::RoomInfoPanel>()
        {
            info.update(cx, |info, cx| info.close_invite_workflow(cx));
        }
    }

    /// A panel and a thread share the column; the later one wins.
    pub fn open_panel(&mut self, panel: Panel, window: &mut Window, cx: &mut Context<Self>) {
        if self.thread_shown(cx) {
            self.close_thread(cx);
        }
        // Re-opening Room Info for the same room keeps the existing panel and
        // any in-progress invite workflow attached to it.
        if matches!(panel, Panel::RoomInfo { .. })
            && self.panel.as_ref().is_some_and(|(open, _)| *open == panel)
        {
            self.panel_pending = self.thread_shown(cx);
            let shown = &self.store.read(cx).state().navigation;
            self.panel_beside = (shown.active_room_id.clone(), shown.active_space_id.clone());
            window.blur(cx);
            cx.notify();
            return;
        }
        let keep_invite = match (&self.panel, &panel) {
            (Some((Panel::RoomInfo { room_id: open }, _)), Panel::Invite { room_id: next })
                if open == next =>
            {
                crate::panels::room_info::has_return_to_invite(self.store.read(cx).state(), open)
            }
            _ => false,
        };
        if let Some((_, old_view)) = self.panel.take()
            && let Ok(info) = old_view.downcast::<crate::panels::room_info::RoomInfoPanel>()
        {
            if keep_invite {
                info.update(cx, |info, _| info.keep_invite_workflow());
            } else {
                info.update(cx, |info, cx| info.close_invite_workflow(cx));
            }
        }
        let view = panel.build_with_invite_resume(self.store.clone(), keep_invite, window, cx);
        self.panel_pending = self.thread_shown(cx);
        let shown = &self.store.read(cx).state().navigation;
        self.panel_beside = (shown.active_room_id.clone(), shown.active_space_id.clone());
        self.panel = Some((panel, view));
        // The panel may cover the composer that has the keyboard.
        window.blur(cx);
        cx.notify();
    }

    pub fn close_panel(&mut self, cx: &mut Context<Self>) {
        self.clear_panel(cx);
        cx.notify();
    }

    fn panel_pane(&self, cx: &mut Context<Self>) -> Option<Div> {
        let (panel, view) = self.panel.as_ref()?;
        let state = self.store.read(cx).state();
        let (title, count) = (panel.title_in(state), panel.subtitle(state));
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
                                .child(title),
                        )
                        .children(count.map(|count| {
                            div()
                                .flex_none()
                                .text_sm()
                                .text_color(cx.theme().muted_foreground)
                                .child(count)
                        }))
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

    /// The timeline of the open room.
    pub fn room_timeline(&self) -> Option<&Entity<TimelineView>> {
        self.room.as_ref().map(|pane| &pane.timeline)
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

    /// Keys that no widget owns: an Escape that closes the thread, and a
    /// character typed with nothing to receive it. True when handled.
    fn on_keystroke(
        &mut self,
        keystroke: &Keystroke,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if !self.usable(cx) || self.dialog_open(window, cx) || self.composing(cx) {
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
        // So does a player in a row.
        if self.media.read(cx).players.focused(window, cx) {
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
                | Command::OpenAccountSettings
                | Command::SignOut
                | Command::About
                | Command::ShowHelp
                | Command::CheckForUpdates
                | Command::ImportElementKeys
                | Command::ZoomIn
                | Command::ZoomOut
                | Command::ResetZoom
                | Command::ToggleFullscreen
                | Command::Quit
                | Command::CloseWindow
        );
        let ready = self.usable(cx);
        // Formatting goes to the field being written in, also in a dialog.
        if let Some(field) = crate::composer::field::focused(window, cx) {
            if let Some(format) = format_of(command) {
                field.update(cx, |field, cx| field.format(format, window, cx));
                return;
            }
            if matches!(command, Command::TogglePreview) {
                field.update(cx, |field, cx| field.toggle_preview(window, cx));
                return;
            }
        }
        if !app_level && (!ready || self.dialog_open(window, cx) || self.composing(cx)) {
            return;
        }
        match command {
            Command::Quit => cx.quit(),
            Command::CloseWindow => crate::resident::close(cx),
            Command::OpenSettings => {
                if ready {
                    window.close_all_dialogs(cx);
                    SettingsDialog::open_app(self.store.clone(), window, cx);
                }
            }
            Command::OpenAccountSettings => {
                if ready {
                    window.close_all_dialogs(cx);
                    SettingsDialog::open(self.store.clone(), window, cx);
                }
            }
            // The same confirmation as the rail's menu.
            Command::SignOut => {
                if ready {
                    window.close_all_dialogs(cx);
                    crate::settings::confirm_sign_out(self.store.clone(), window, cx);
                }
            }
            Command::About => crate::about::open(window, cx),
            Command::ShowHelp => {
                window.close_all_dialogs(cx);
                crate::settings::open_help(window, cx);
            }
            Command::CheckForUpdates => {
                window.close_all_dialogs(cx);
                crate::updates::check(self.store.clone(), window, cx);
            }
            Command::ImportElementKeys => {
                if ready {
                    window.close_all_dialogs(cx);
                    crate::settings::migration::open(self.store.clone(), window, cx);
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
            Command::VisitedBack => self.visit(true, window, cx),
            Command::VisitedForward => self.visit(false, window, cx),
            Command::GoHome => {
                self.return_to_room(window, cx);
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
                if !self.sidebar_visible
                    && self.sidebar_focus.contains_focused(window, cx)
                    && let Some(pane) = self.active_pane(window, cx)
                {
                    pane.composer
                        .clone()
                        .update(cx, |c, cx| c.focus(window, cx));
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
                        .read(cx)
                        .field()
                        .clone()
                        .update(cx, |field, cx| field.toggle_preview(window, cx));
                }
            }
            Command::NextLandmark => self.move_landmark(1, window, cx),
            Command::PreviousLandmark => self.move_landmark(-1, window, cx),
            Command::FormatBold
            | Command::FormatItalic
            | Command::FormatLink
            | Command::FormatCode
            | Command::FormatQuote => {
                // Nothing is being written.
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
                self.return_to_room(window, cx);
                self.store.read(cx).bridge().select_room(room_id.clone());
            }
        }
        if let Some(root) = target.thread_root_event_id {
            self.open_thread(room_id, root, ThreadOpenIntent::ExistingThread, cx);
        }
    }

    /// Whether the title bar renders the full signed-in search, scope, and
    /// settings controls (rather than only the Diagnostics button).
    pub(crate) fn has_full_title_tools(&self, cx: &App) -> bool {
        self.usable(cx)
    }

    /// What the title bar offers for this account.
    pub(crate) fn title_tools(
        &mut self,
        layout: crate::shell::TitleBarLayout,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let store = self.store.clone();
        let report_store = store.clone();
        let diagnostics = Button::new("title-diagnostics")
            .ghost()
            .small()
            .flex_none()
            .icon(Icon::empty().path("icons/bug.svg"))
            .tooltip(i18n::t("diagnostics.open"))
            .on_click(move |_, window, cx| {
                crate::diagnostics::open(report_store.clone(), window, cx);
            });
        // A sign-in that fails needs its report too.
        if !self.usable(cx) {
            return Some(
                h_flex()
                    .flex_none()
                    .justify_end()
                    .px(px(8.))
                    .child(diagnostics)
                    .into_any_element(),
            );
        }
        let tokens = theme::tokens(cx);
        let state = self.store.read(cx).state().clone();
        let room_name = self.active_room(cx).map(|room| room.display_label.clone());
        let space_name = compose_sidebar_for_state(&state)
            .space_rail
            .into_iter()
            .find(|space| space.is_active)
            .map(|space| space.display_name);
        let placeholder = match self.search_scope {
            SearchScope::All => i18n::t("workspace.searchEverywhere"),
            SearchScope::Room => match room_name.as_deref().map(str::trim) {
                Some(name) if !name.is_empty() => {
                    i18n::tf("workspace.searchInRoom", &[("roomName", name)])
                }
                _ => i18n::t("workspace.search"),
            },
            SearchScope::Space => i18n::tf(
                "workspace.searchPlaceholder",
                &[("spaceName", space_name.as_deref().unwrap_or_default())],
            ),
        };
        let scope_label = i18n::t(match self.search_scope {
            SearchScope::Room => "search.scopeRoom",
            SearchScope::Space => "search.scopeSpace",
            SearchScope::All => "search.scopeAll",
        });
        let scope_title = i18n::t("workspace.searchScope");
        let scope_compact_label: SharedString = format!("{scope_title}: {scope_label}").into();
        let weak = cx.weak_entity();
        let current = self.search_scope;
        let search = if layout.compact_search {
            Button::new("title-search")
                .outline()
                .small()
                .flex_none()
                .icon(IconName::Search)
                .accessibility_label(i18n::t("workspace.search"))
                .tooltip(placeholder)
                .on_click(cx.listener(|this, _, window, cx| this.open_scoped_search(window, cx)))
                .into_any_element()
        } else {
            Button::new("title-search")
                .outline()
                .flex_1()
                .min_w_0()
                .max_w(px(560.))
                .h(px(30.))
                .px(px(12.))
                .bg(cx.theme().background)
                .cursor_text()
                .accessibility_label(i18n::t("workspace.search"))
                .tooltip(placeholder.clone())
                .child(
                    h_flex()
                        .w_full()
                        .min_w_0()
                        .gap(px(10.))
                        .items_center()
                        .child(
                            Icon::new(IconName::Search)
                                .small()
                                .flex_none()
                                .text_color(cx.theme().muted_foreground),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .text_left()
                                .text_sm()
                                .text_color(rgb(tokens.faint))
                                .child(placeholder),
                        ),
                )
                .on_click(cx.listener(|this, _, window, cx| this.open_scoped_search(window, cx)))
                .into_any_element()
        };
        let scope = Button::new("title-scope")
            .outline()
            .small()
            .flex_none()
            .icon(IconName::ChevronsUpDown)
            .when(!layout.compact_scope, |this| {
                this.max_w(px(layout.scope_max_width))
                    .label(scope_label)
                    .tooltip(scope_title)
            })
            .when(layout.compact_scope, |this| {
                this.accessibility_label(scope_compact_label.clone())
                    .tooltip(scope_compact_label)
            })
            .dropdown_menu_with_anchor(Anchor::TopRight, move |menu, _, _| {
                [
                    ("search.scopeRoom", SearchScope::Room),
                    ("search.scopeSpace", SearchScope::Space),
                    ("search.scopeAll", SearchScope::All),
                ]
                .into_iter()
                .fold(menu, |menu, (label, scope)| {
                    let weak = weak.clone();
                    menu.item(
                        PopupMenuItem::new(i18n::t(label))
                            .checked(current == scope)
                            .on_click(move |_, _, cx| {
                                let _ = weak.update(cx, |this, cx| {
                                    this.search_scope = scope;
                                    cx.notify();
                                });
                            }),
                    )
                })
            });
        Some(
            h_flex()
                .id("title-tools")
                .flex_none()
                .min_w_0()
                .when(!layout.compact_search, |this| {
                    this.w(px(layout.tools_width))
                })
                .gap(px(layout.tools_gap))
                .items_center()
                .justify_end()
                .child(search)
                .child(div().flex_none().child(scope))
                .child(
                    Button::new("title-settings")
                        .ghost()
                        .small()
                        .flex_none()
                        .icon(IconName::Settings)
                        .tooltip(i18n::t("settings.appSettings"))
                        .on_click(move |_, window, cx| {
                            SettingsDialog::open_app(store.clone(), window, cx);
                        }),
                )
                .child(diagnostics)
                .into_any_element(),
        )
    }

    /// The title bar's search, limited as its scope says.
    fn open_scoped_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let state = self.store.read(cx).state().clone();
        let room = state.navigation.active_room_id.clone();
        let space = state.navigation.active_space_id.clone();
        self.sidebar
            .update(cx, |s, cx| match (self.search_scope, room, space) {
                (SearchScope::Room, Some(room_id), _) => s.open_search_in_room(room_id, window, cx),
                (SearchScope::Space, _, Some(space_id)) => {
                    s.open_search_in_space(space_id, window, cx)
                }
                _ => s.open_search(window, cx),
            });
    }

    fn active_room<'a>(&self, cx: &'a App) -> Option<&'a RoomSummary> {
        let state = self.store.read(cx).state();
        let id = state.navigation.active_room_id.as_ref()?;
        state.rooms.iter().find(|room| room.room_id == *id)
    }

    /// The room's list entry, which carries its access condition.
    fn active_item(&self, cx: &App) -> Option<RoomListItem> {
        let state = self.store.read(cx).state();
        let id = state.navigation.active_room_id.as_deref()?;
        let sections = compose_sidebar_for_state(state).sections;
        [
            sections.favourites,
            sections.rooms,
            sections.people,
            sections.low_priority,
            sections.not_joined,
        ]
        .into_iter()
        .flatten()
        .find(|item| item.room_id == id)
    }

    fn room_header(&self, window: &Window, cx: &mut Context<Self>) -> impl IntoElement {
        let summary = self.active_room(cx).cloned();
        let (title, room_id) = summary
            .as_ref()
            .map(|room| {
                (
                    SharedString::from(room.display_label.clone()),
                    room.room_id.clone(),
                )
            })
            .unwrap_or_default();
        let scale = window.rem_size() / px(16.);
        // The pills keep their icons when the window is too narrow for their words.
        // A side panel or thread takes its part of the width too.
        let beside = self.panel.is_some() || self.thread.is_some();
        let narrow = window.viewport_size().width < px(if beside { 1470. } else { 1100. }) * scale;
        let compact = window.viewport_size().width < px(760.) * scale;
        let access = self
            .active_item(cx)
            .map(|item| Access::of_room(&item, summary.as_ref().is_some_and(|room| room.is_dm)));
        let (muted, border) = (cx.theme().muted_foreground, cx.theme().border);
        let store = self.store.clone();
        let picture = summary.as_ref().map(|room| {
            let seed = avatar::room_seed(self.store.read(cx).state(), &room.room_id);
            avatar::avatar(
                &store,
                room.avatar.as_ref(),
                &room.display_label,
                &seed,
                32.,
                cx,
            )
        });
        let pill = |id: &'static str, icon: Icon, text: SharedString, tip: SharedString| {
            h_flex()
                .id(id)
                .flex_none()
                .h(px(26.))
                .px(px(10.))
                .gap(px(6.))
                .items_center()
                .rounded_full()
                .border_1()
                .border_color(border)
                .text_color(muted)
                .text_size(px(12.))
                .font_weight(FontWeight::SEMIBOLD)
                .whitespace_nowrap()
                .tooltip(crate::sidebar::header_tip(tip))
                .child(icon.small())
                .when(!narrow, |this| this.child(text))
        };
        let encryption = summary.as_ref().map(|room| {
            let (icon, text, tip) = if room.is_encrypted {
                (
                    "icons/lock-keyhole.svg",
                    "room.statusEncrypted",
                    "room.encryptedDescription",
                )
            } else {
                (
                    "icons/lock-open.svg",
                    "room.statusNotEncrypted",
                    "room.notEncryptedDescription",
                )
            };
            pill(
                "room-encryption",
                Icon::empty().path(icon),
                i18n::t(text),
                i18n::t(tip),
            )
        });
        let access_pill = access.map(|access| {
            let info = Panel::RoomInfo {
                room_id: room_id.clone(),
            };
            pill(
                "room-access",
                access.icon(),
                access.label.clone(),
                access.description.clone(),
            )
            .test_support()
            .cursor_pointer()
            .on_click(
                cx.listener(move |this, _, window, cx| this.open_panel(info.clone(), window, cx)),
            )
        });
        let weak = cx.weak_entity();
        let panel_button = |id: &'static str,
                            icon: &'static str,
                            panel: Panel,
                            label: SharedString,
                            cx: &mut Context<Self>| {
            let shown = self.panel.as_ref().is_some_and(|(open, _)| *open == panel);
            Button::new(id)
                .ghost()
                .small()
                .icon(Icon::empty().path(icon))
                .tooltip(label)
                .selected(shown)
                .on_click(cx.listener(move |this, _, window, cx| {
                    if shown {
                        this.close_panel(cx);
                    } else {
                        this.open_panel(panel.clone(), window, cx);
                    }
                }))
        };
        let more_room = room_id.clone();
        let more_name = title.to_string();
        let more = Button::new("room-more")
            .ghost()
            .small()
            .icon(Icon::empty().path("icons/ellipsis.svg"))
            .tooltip(i18n::t("room.roomInfo"))
            .dropdown_menu(move |menu, _, _| {
                let open = |label: &'static str, panel: Panel| {
                    PopupMenuItem::new(i18n::t(label))
                        .on_click(move |_, _, cx| crate::panels::open(panel.clone(), cx))
                };
                let (search_weak, search_room) = (weak.clone(), more_room.clone());
                let (leave_weak, leave_room, leave_name) =
                    (weak.clone(), more_room.clone(), more_name.clone());
                menu.item(open(
                    "room.roomInfo",
                    Panel::RoomInfo {
                        room_id: more_room.clone(),
                    },
                ))
                .item(open(
                    "timeline.pinnedMessages",
                    Panel::Pinned {
                        room_id: more_room.clone(),
                    },
                ))
                .item(
                    PopupMenuItem::new(i18n::t("context.searchInRoom")).on_click(
                        move |_, window, cx| {
                            let _ = search_weak.update(cx, |this, cx| {
                                let room = search_room.clone();
                                this.sidebar
                                    .update(cx, |s, cx| s.open_search_in_room(room, window, cx));
                            });
                        },
                    ),
                )
                .separator()
                .item(
                    PopupMenuItem::new(i18n::t("context.leaveRoom"))
                        .danger()
                        .on_click(move |_, window, cx| {
                            let _ = leave_weak.update(cx, |this, cx| {
                                crate::sidebar::confirm_leave(
                                    this.store.clone(),
                                    leave_room.clone(),
                                    leave_name.clone(),
                                    window,
                                    cx,
                                );
                            });
                        }),
                )
            });
        let latest = Button::new("room-latest")
            .outline()
            .small()
            .icon(Icon::empty().path("icons/arrow-down.svg"))
            .tooltip(i18n::t("timeline.latest"))
            .on_click(cx.listener(|this, _, window, cx| {
                this.run_command(Command::JumpToLatestMessage, window, cx)
            }));
        let date_room = room_id.clone();
        let date = Button::new("room-date")
            .ghost()
            .small()
            .icon(Icon::empty().path("icons/calendar-days.svg"))
            .tooltip(i18n::t("timeline.jumpToDate"))
            .on_click(cx.listener(move |this, _, window, cx| {
                crate::date_jump::open(this.store.clone(), date_room.clone(), window, cx)
            }));
        let people = panel_button(
            "room-people",
            "icons/users.svg",
            Panel::People {
                room_id: room_id.clone(),
            },
            i18n::t("panel.people"),
            cx,
        );
        let files = panel_button(
            "room-files",
            "icons/image.svg",
            Panel::Files {
                room_id: room_id.clone(),
            },
            i18n::t("mediaGallery.open"),
            cx,
        );
        let thread_unread = self
            .active_item(cx)
            .map_or(0, |item| item.thread_unread_count);
        let threads_label = if thread_unread > 0 {
            SharedString::from(format!(
                "{} · {}",
                i18n::t("workspace.threads"),
                i18n::tf(
                    "timeline.threadNotificationCount",
                    &[("count", &thread_unread.to_string())]
                )
            ))
        } else {
            i18n::t("workspace.threads")
        };
        let threads = panel_button(
            "room-threads",
            "icons/message-circle.svg",
            Panel::Threads { room_id },
            threads_label,
            cx,
        );
        let threads = div()
            .relative()
            .flex_none()
            .child(threads)
            .when(thread_unread > 0, |this| {
                this.child(
                    div()
                        .absolute()
                        .top(px(-3.))
                        .right(px(-3.))
                        .h(px(18.))
                        .min_w(px(18.))
                        .px(px(3.))
                        .flex()
                        .items_center()
                        .justify_center()
                        .rounded_full()
                        .bg(rgb(theme::tokens(cx).unread))
                        .text_color(white())
                        .text_size(px(11.))
                        .line_height(relative(1.))
                        .font_weight(FontWeight::BOLD)
                        .child(if thread_unread > 99 {
                            "99+".to_owned()
                        } else {
                            thread_unread.to_string()
                        }),
                )
            });
        h_flex()
            .w_full()
            .flex_none()
            .min_h(px(if compact { 56. } else { 62. }))
            .px(px(if compact { 12. } else { 20. }))
            .gap_3()
            .items_center()
            .border_b_1()
            .border_color(border)
            .child(
                h_flex()
                    .flex_1()
                    .min_w_0()
                    .overflow_hidden()
                    .gap(px(10.))
                    .items_center()
                    .children(picture)
                    .child(
                        div()
                            .min_w(px(72.))
                            .truncate()
                            .text_size(px(if compact { 18. } else { 20. }))
                            .font_weight(FontWeight::BOLD)
                            .child(title),
                    )
                    // A pill that does not fit moves to a second line, which is cut
                    // off whole; the encryption one always has its place.
                    .child(
                        h_flex()
                            .flex_1()
                            .min_w(px(38.))
                            .h(px(26.))
                            .overflow_hidden()
                            .flex_wrap()
                            .gap(px(10.))
                            .children(encryption)
                            .children(access_pill),
                    ),
            )
            .child(
                h_flex()
                    .flex_none()
                    .gap(px(6.))
                    .items_center()
                    .child(latest)
                    .child(date)
                    .child(people)
                    .child(files)
                    .child(threads)
                    .child(more),
            )
    }

    /// The thread as Core reports it: opening takes a server round trip.
    fn thread_pane(&self, cx: &mut Context<Self>) -> Option<Div> {
        if let Some(thread) = &self.thread {
            return Some(pane(self.thread_header(cx), None, thread));
        }
        let state = self.store.read(cx).state().clone();
        let body = match &state.thread {
            ThreadPaneState::Opening { .. } => empty_pane(cx).child(Spinner::new()),
            ThreadPaneState::Failed {
                room_id,
                root_event_id,
                intent,
                failure_kind,
            } => {
                let (room_id, root_event_id, intent) =
                    (room_id.clone(), root_event_id.clone(), intent.clone());
                let failure_text = thread_failure_text(*failure_kind);
                empty_pane(cx)
                    .px_4()
                    .child(
                        div()
                            .debug_selector(|| "thread-load-error".to_owned())
                            .text_center()
                            .child(failure_text.clone())
                            .test_text(failure_text),
                    )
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

    /// In-progress notice while Core opens an event navigation target (#1146, #1848).
    fn navigation_opening(&self, state: &AppState, cx: &mut Context<Self>) -> Option<AnyElement> {
        if !matches!(
            state.navigation.event_navigation,
            EventNavigationState::Opening { .. }
        ) {
            return None;
        }
        let text = i18n::t("navigation.opening");
        let theme = cx.theme();
        Some(
            h_flex()
                .id("navigation-opening")
                .test_support()
                .w_full()
                .flex_none()
                .px_4()
                .py_2()
                .gap_2()
                .items_center()
                .border_b_1()
                .border_color(theme.border)
                .bg(theme.muted)
                .child(Spinner::new().with_size(Size::XSmall))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .text_sm()
                        .text_color(theme.foreground)
                        .child(text.clone())
                        .test_text(text),
                )
                .child(
                    Button::new("navigation-opening-cancel")
                        .ghost()
                        .small()
                        .label(i18n::t("action.cancel"))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.store.read(cx).bridge().send(|request_id| {
                                CoreCommand::App(AppCommand::CloseFocusedContext { request_id })
                            });
                        })),
                )
                .into_any_element(),
        )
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
                    .tooltip(i18n::tf(
                        "action.close",
                        &[("title", &i18n::t("panel.thread"))],
                    ))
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
        .bg(cx.theme().background)
}

/// The error copy shown in the thread pane when opening a thread fails.
pub fn thread_failure_text(kind: OperationFailureKind) -> SharedString {
    i18n::t(match kind {
        OperationFailureKind::Forbidden | OperationFailureKind::NotFound => {
            "timeline.threadRootNotVisible"
        }
        _ => "timeline.threadLoadFailed",
    })
}

/// Clickable banner above a room's timeline showing the count of pinned
/// messages (`Pinned · {count}`), hidden when the room has no pinned messages.
pub fn pinned_messages_banner(room_id: String, count: usize, cx: &App) -> Option<AnyElement> {
    if count == 0 {
        return None;
    }
    let theme = cx.theme();
    let label = i18n::tf(
        "timeline.pinnedMessagesCount",
        &[("count", &count.to_string())],
    );
    Some(
        h_flex()
            .id("pinned-messages-entry")
            .debug_selector(|| "pinned-messages-banner".to_owned())
            .test_support()
            .role(Role::Button)
            .aria_label(label.clone())
            .w_full()
            .flex_none()
            .px_4()
            .py(px(6.))
            .gap(px(6.))
            .items_center()
            .border_b_1()
            .border_color(theme.border)
            .bg(theme.muted.opacity(0.45))
            .hover(|s| s.bg(theme.muted))
            .cursor_pointer()
            .text_xs()
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(theme.foreground)
            .child(
                Icon::empty()
                    .path("icons/pin.svg")
                    .size(px(13.))
                    .text_color(theme.muted_foreground),
            )
            .child(div().child(label.clone()).test_text(label))
            .on_click(move |_, _, cx| {
                crate::panels::open(
                    Panel::Pinned {
                        room_id: room_id.clone(),
                    },
                    cx,
                );
            })
            .into_any_element(),
    )
}

fn pane(header: impl IntoElement, banner: Option<AnyElement>, pane: &Pane) -> Div {
    v_flex()
        .flex_1()
        .min_w_0()
        .h_full()
        .child(header)
        .children(banner)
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
        let ready = self.usable(cx);
        if !ready {
            return self.session.clone().into_any_element();
        }
        let width = window.viewport_size().width;
        let border = cx.theme().border;
        // Columns keep their proportion to the text when it is zoomed.
        let scale = window.rem_size() / px(16.);
        let sidebar_width = (px(self.sidebar_width) * scale)
            .clamp(px(MIN_SIDEBAR) * scale, px(MAX_SIDEBAR) * scale)
            .min(width * 0.45);
        // The conversation keeps at least half of the window.
        let right_width = (px(self.right_width) * scale)
            .clamp(px(MIN_RIGHT) * scale, px(MAX_RIGHT) * scale)
            .min((width * 0.5).max(px(MIN_RIGHT) * scale));
        // A thread needs room beside the conversation, or it takes its place.
        let beside = width >= px(960.) * (window.rem_size() / px(16.));
        let thread = self.panel_pane(cx).or_else(|| self.thread_pane(cx));
        let state = self.store.read(cx).state().clone();
        let model = compose_sidebar_for_state(&state);
        let rail = rail::rail(
            &self.store,
            &state,
            &model,
            self.saved_open(),
            &self.rail_scroll,
            cx,
        );
        let other = match &self.main_view {
            MainView::Room => None,
            MainView::Activity(view) | MainView::Invites(view) | MainView::Explore(view) => {
                Some(view.clone())
            }
        };
        // A conversation that is not drawn does not go on sounding.
        let room_drawn = other.is_none() && (beside || thread.is_none());
        let thread_drawn = self.panel_pane(cx).is_none();
        for (pane, drawn) in [(&self.room, room_drawn), (&self.thread, thread_drawn)] {
            if let Some(pane) = pane {
                pane.timeline
                    .update(cx, |timeline, cx| timeline.set_pane_drawn(drawn, cx));
                if !drawn {
                    let owner = pane.timeline.entity_id();
                    self.media
                        .update(cx, |media, _| media.players.release_owner(owner));
                }
            }
        }
        let (main, thread) = match (other, &self.room, thread) {
            (_, _, Some(thread)) if !beside => (thread, None),
            (Some(view), _, thread) => (v_flex().flex_1().min_w_0().h_full().child(view), thread),
            (None, Some(room), thread) => {
                let pinned_count = state
                    .room_interactions
                    .get(room.timeline.read(cx).key().room_id())
                    .map_or(0, |r| r.pinned_events.len());
                let banner = pinned_messages_banner(
                    room.timeline.read(cx).key().room_id().to_owned(),
                    pinned_count,
                    cx,
                );
                (pane(self.room_header(window, cx), banner, room), thread)
            }
            (None, None, thread) => (empty_pane(cx).child(i18n::t("room.noRoomSelected")), thread),
        };
        h_flex()
            .size_full()
            .items_start()
            .bg(cx.theme().background)
            .text_color(cx.theme().foreground)
            .on_mouse_move(cx.listener(move |this, event: &MouseMoveEvent, _, cx| {
                let Some((edge, from, start)) = this.resizing else {
                    return;
                };
                if event.pressed_button != Some(MouseButton::Left) {
                    this.resizing = None;
                    return;
                }
                let moved = f32::from((event.position.x - from) / scale);
                match edge {
                    Edge::Sidebar => {
                        this.sidebar_width = (start + moved).clamp(MIN_SIDEBAR, MAX_SIDEBAR)
                    }
                    // The panel grows as the pointer goes left.
                    Edge::Right => this.right_width = (start - moved).clamp(MIN_RIGHT, MAX_RIGHT),
                }
                cx.notify();
            }))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    if this.resizing.take().is_some() {
                        let (sidebar, right) = (this.sidebar_width, this.right_width);
                        this.remember(cx, |layout| {
                            layout.sidebar = Some(sidebar);
                            layout.right = Some(right);
                        });
                    }
                }),
            )
            .child(rail)
            .when(self.sidebar_visible, |this| {
                this.child(
                    div()
                        .id("sidebar-region")
                        .track_focus(&self.sidebar_focus)
                        .relative()
                        .w(sidebar_width)
                        .flex_none()
                        .h_full()
                        .bg(cx.theme().sidebar)
                        .border_r_1()
                        .border_color(border)
                        .child(self.sidebar.clone())
                        .child(
                            div()
                                .id("sidebar-resizer")
                                .absolute()
                                .top_0()
                                .bottom_0()
                                .right(px(-3.))
                                .w(px(6.))
                                .cursor_col_resize()
                                .on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(move |this, event: &MouseDownEvent, _, _| {
                                        this.resizing = Some((
                                            Edge::Sidebar,
                                            event.position.x,
                                            this.sidebar_width,
                                        ));
                                    }),
                                ),
                        ),
                )
            })
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .child(self.own_sessions.clone())
                    .child(self.key_question.clone())
                    .children(self.navigation_opening(&state, cx))
                    .child(div().flex().w_full().flex_1().min_h_0().child(main)),
            )
            .children(thread.map(|thread| {
                div()
                    .id("right-region")
                    .relative()
                    .flex()
                    .w(right_width)
                    .flex_none()
                    .h_full()
                    .border_l_1()
                    .border_color(border)
                    // The side pane is tinted, its header is not.
                    .bg(rgb(crate::theme::tokens(cx).brand_weak))
                    .child(thread)
                    .child(
                        div()
                            .id("right-resizer")
                            .absolute()
                            .top_0()
                            .bottom_0()
                            .left(px(-3.))
                            .w(px(6.))
                            .cursor_col_resize()
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |this, event: &MouseDownEvent, _, _| {
                                    this.resizing =
                                        Some((Edge::Right, event.position.x, this.right_width));
                                }),
                            ),
                    )
            }))
            .into_any_element()
    }
}
