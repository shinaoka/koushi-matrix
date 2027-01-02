//! A scrolling timeline (room or thread) over Core's bounded display window.

use std::{
    cell::{Cell, RefCell},
    collections::HashSet,
    rc::Rc,
    time::Duration,
};

use gpui_kit::base::TestTextExt as _;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    component::{
        ActiveTheme as _, IconName, Sizable as _,
        button::Button,
        scroll::{ScrollableElement as _, ScrollbarHandle},
        spinner::Spinner,
        v_flex,
    },
    *,
};
use koushi_gpui_bridge::{
    protocol::{
        AppCommand, CoreCommand, PaginationDirection, PaginationState, RequestId,
        TimelineBottomArrival, TimelineCommand, TimelineItem, TimelineItemId, TimelineKey,
        TimelineKind, TimelineSendState, TimelineViewportObservation,
    },
    timeline::{ListOp, TimelineModel},
};

use crate::{
    i18n::t,
    media::MediaCache,
    row::{self, RowEvent},
    store::{Store, StoreEvent},
};

/// Rows left before the edge of the loaded window when the next page is asked for.
const PREFETCH_ROWS: usize = 15;
/// The height a row counts for in the scrollbar until it is drawn. With none,
/// the bar could not reach rows that were never on screen.
const ROW_ESTIMATE: Pixels = px(48.);
const VIEWPORT_REPORT_DELAY: Duration = Duration::from_millis(100);
const KEY_REQUEST_TOAST_DURATION: Duration = Duration::from_secs(4);

/// Resolves which row carries the "Read up to here" divider below it, matching
/// Tauri's `effectiveReadMarkerRowId`: starts at `read_marker_display_event_id`
/// and advances across presentation rows (date dividers) followed by the
/// current user's own in-flight sending messages.
pub fn effective_read_marker_index(
    items: &[TimelineItem],
    read_marker_display_event_id: Option<&str>,
    current_user_id: Option<&str>,
) -> Option<usize> {
    let target = read_marker_display_event_id?;
    let mut index = items.iter().position(
        |item| matches!(&item.id, TimelineItemId::Event { event_id } if event_id == target),
    )?;
    if let Some(me) = current_user_id {
        loop {
            let mut next = index + 1;
            while next < items.len() && is_presentation_item(&items[next]) {
                next += 1;
            }
            if next >= items.len() || !is_in_flight_own_item(&items[next], me) {
                break;
            }
            index = next;
        }
    }
    Some(index)
}

fn is_presentation_item(item: &TimelineItem) -> bool {
    matches!(&item.id, TimelineItemId::Synthetic { .. })
}

fn is_in_flight_own_item(item: &TimelineItem, current_user_id: &str) -> bool {
    item.sender.as_deref() == Some(current_user_id)
        && matches!(&item.id, TimelineItemId::Transaction { .. })
        && matches!(&item.send_state, Some(TimelineSendState::Sending))
}

/// The parts of Core's state that change what rows show, as two numbers: the
/// history-key request of the room, and whether its gaps are being repaired.
fn chrome_fingerprint(state: &koushi_gpui_bridge::state::AppState, room_id: &str) -> (u64, u64) {
    use std::hash::{Hash as _, Hasher as _};
    let mut history = std::collections::hash_map::DefaultHasher::new();
    if let Some(keys) = state.room_management.history_keys.get(room_id) {
        keys.generation.hash(&mut history);
        format!("{:?}", keys.status).hash(&mut history);
    }
    let mut gaps = std::collections::hash_map::DefaultHasher::new();
    row::bars::repair_failed(&state.timeline.continuity).hash(&mut gaps);
    (history.finish(), gaps.finish())
}

/// The list as its scrollbar moves it. The list tells its scroll handler only
/// about the wheel, so a move by the bar is noted here for the next frame.
#[derive(Clone)]
struct Scrolled {
    list: ListState,
    moved: Rc<Cell<bool>>,
}

impl ScrollbarHandle for Scrolled {
    fn viewport_bounds(&self) -> Bounds<Pixels> {
        ScrollbarHandle::viewport_bounds(&self.list)
    }

    fn offset(&self) -> Point<Pixels> {
        ScrollbarHandle::offset(&self.list)
    }

    fn set_offset(&self, offset: Point<Pixels>) {
        self.moved.set(true);
        ScrollbarHandle::set_offset(&self.list, offset);
    }

    fn content_size(&self) -> Size<Pixels> {
        ScrollbarHandle::content_size(&self.list)
    }

    fn start_drag(&self) {
        ScrollbarHandle::start_drag(&self.list);
    }

    fn end_drag(&self) {
        ScrollbarHandle::end_drag(&self.list);
    }
}

pub struct TimelineView {
    store: Entity<Store>,
    media: Entity<MediaCache>,
    model: TimelineModel,
    list: ListState,
    visible: std::ops::Range<usize>,
    /// The reader moved the list since it opened, so reaching the bottom counts
    /// as reading.
    user_scrolled: bool,
    moved_by_bar: Rc<Cell<bool>>,
    last_report: Option<TimelineViewportObservation>,
    report: Option<Task<()>>,
    /// The last report found nothing painted yet, as in a hidden window; the
    /// next frame has to report again.
    unmeasured: bool,
    /// The bar moved the list: which rows are near is known at the next report.
    page_after_report: bool,
    painted: Rc<RefCell<Vec<(usize, Bounds<Pixels>)>>>,
    pane_drawn: bool,
    preview_rows_changed: bool,
    highlighted: Option<String>,
    pending_reveal: bool,
    follows_tail: bool,
    /// Notice groups the reader opened; forgotten with the view.
    open_groups: HashSet<String>,
    /// Events whose link previews were asked for and are still pending.
    previews_requested: HashSet<String>,
    /// What Core's profile cache held at the last paint: a quote names its sender
    /// from that cache, so a new or changed profile repaints the rows.
    profiles_seen:
        koushi_gpui_bridge::state::SharedMap<String, koushi_gpui_bridge::state::UserProfile>,
    signals_seen: koushi_state::SharedMap<String, koushi_state::RoomLiveSignals>,
    /// Live sender presence map last observed, so presence dots update promptly.
    presence_seen:
        koushi_gpui_bridge::state::SharedMap<String, koushi_gpui_bridge::state::PresenceKind>,
    /// Whether sending was admitted at the last snapshot (switches queued rows
    /// between "Sending" and "Waiting to send").
    send_admitted_seen: bool,
    /// Effective row index carrying the "Read up to here" divider below it.
    read_marker_ix: Option<usize>,
    /// Short-lived acknowledgement toast after clicking "Request keys and retry".
    key_request_toast: Option<RequestId>,
    key_request_toast_timer: Option<Task<()>>,
    /// What rows draw from Core's state alone: history-key requests and the
    /// repair of gaps. A change repaints and measures the rows that show it.
    chrome_seen: (u64, u64),
    focus: FocusHandle,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<RowEvent> for TimelineView {}

impl TimelineView {
    pub fn new(
        store: Entity<Store>,
        media: Entity<MediaCache>,
        key: TimelineKey,
        cx: &mut Context<Self>,
    ) -> Self {
        // Rows beyond the overdraw have no height yet, and one scroll step past
        // it would skip all of them; keep it larger than any real step.
        let list = ListState::new(0, ListAlignment::Bottom, px(1600.));
        list.set_follow_mode(FollowMode::Tail);
        let this = cx.weak_entity();
        list.set_scroll_handler(move |event, _, cx| {
            let visible = event.visible_range.clone();
            // The list is borrowed while it reports, so act after this event.
            let this = this.clone();
            cx.defer(move |cx| {
                let _ = this.update(cx, |this, cx| {
                    this.user_scrolled = true;
                    this.visible = visible;
                    this.release_players(this.visible.clone(), cx);
                    this.after_layout(cx);
                    cx.notify();
                });
            });
        });
        let subscriptions = vec![
            cx.subscribe(&store, |this, _, event, cx| match event {
                StoreEvent::Timeline(event) => {
                    if !this.model.applies_to(event) {
                        return;
                    }
                    let ops = this.model.apply(event);
                    let rows_changed = !ops.is_empty();
                    this.mirror(ops, cx);
                    if rows_changed {
                        // A message that was redacted or left the list takes its
                        // player with it.
                        this.release_players(0..this.model.items.len(), cx);
                    }
                    this.sync_read_marker(cx);
                }
                StoreEvent::Failed { request_id, .. } => {
                    if this.key_request_toast == Some(*request_id) {
                        this.key_request_toast = None;
                        this.key_request_toast_timer = None;
                        cx.notify();
                    }
                }
                StoreEvent::Lagged => this.replay(cx),
                _ => {}
            }),
            // Media arriving can only change what a row draws, not its height.
            cx.observe(&media, |_, _, cx| cx.notify()),
            cx.observe(&store, |this, _, cx| this.state_changed(cx)),
            // A closing view takes the players of its rows with it.
            {
                let owner = cx.entity_id();
                cx.on_release(move |this, cx| {
                    this.media
                        .update(cx, |media, _| media.players.release_owner(owner));
                })
            },
        ];
        let (profiles_seen, presence_seen, send_admitted_seen) = {
            let state = store.read(cx).state();
            (
                state.profile.users.clone(),
                state.live_signals.presence.clone(),
                state.conversation_access().send_admitted,
            )
        };
        let this = Self {
            signals_seen: store.read(cx).state().live_signals.rooms.clone(),
            store,
            media,
            model: TimelineModel::new(key),
            list,
            visible: 0..0,
            user_scrolled: false,
            moved_by_bar: Rc::default(),
            last_report: None,
            report: None,
            unmeasured: false,
            page_after_report: false,
            painted: Rc::default(),
            pane_drawn: true,
            preview_rows_changed: false,
            highlighted: None,
            pending_reveal: false,
            follows_tail: true,
            open_groups: HashSet::new(),
            previews_requested: HashSet::new(),
            profiles_seen,
            presence_seen,
            send_admitted_seen,
            read_marker_ix: None,
            key_request_toast: None,
            key_request_toast_timer: None,
            chrome_seen: (0, 0),
            focus: cx.focus_handle(),
            _subscriptions: subscriptions,
        };
        this.replay(cx);
        this
    }

    /// Shows the immediate "Decryption key requested" acknowledgement toast for
    /// 4 seconds, clearing early if `request_id` fails.
    pub fn show_key_request_toast(&mut self, request_id: RequestId, cx: &mut Context<Self>) {
        self.key_request_toast = Some(request_id);
        self.key_request_toast_timer = Some(cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(KEY_REQUEST_TOAST_DURATION)
                .await;
            let _ = this.update(cx, |this, cx| {
                if this.key_request_toast == Some(request_id) {
                    this.key_request_toast = None;
                    this.key_request_toast_timer = None;
                    cx.notify();
                }
            });
        }));
        cx.notify();
    }

    fn sync_read_marker(&mut self, cx: &mut Context<Self>) {
        let state = self.store.read(cx).state();
        let has_unread_marker = self
            .model
            .navigation
            .as_ref()
            .and_then(|n| n.first_unread_display_event_id.as_deref())
            .is_some();
        let in_thread = matches!(self.model.key.kind, TimelineKind::Thread { .. });
        let marker_id = if has_unread_marker {
            None
        } else {
            self.model
                .navigation
                .as_ref()
                .and_then(|n| {
                    n.read_marker_display_event_id
                        .as_deref()
                        .or(n.read_marker_event_id.as_deref())
                })
                .or_else(|| {
                    (!in_thread)
                        .then(|| {
                            state
                                .live_signals
                                .rooms
                                .get(self.model.key.room_id())
                                .and_then(|r| r.fully_read_event_id.as_deref())
                        })
                        .flatten()
                })
        };
        let me = row::actions::own_user_id(state);
        let next = effective_read_marker_index(&self.model.items, marker_id, me);
        if next == self.read_marker_ix {
            return;
        }
        let prev = std::mem::replace(&mut self.read_marker_ix, next);
        let mut to_remeasure = Vec::new();
        for ix in [prev, next].into_iter().flatten() {
            if ix < self.model.items.len() {
                to_remeasure.push(ix);
            }
            if ix + 1 < self.model.items.len() {
                to_remeasure.push(ix + 1);
            }
        }
        to_remeasure.sort_unstable();
        to_remeasure.dedup();
        if !to_remeasure.is_empty() {
            if !self.follows_tail {
                self.hold_position();
            }
            self.painted.borrow_mut().clear();
            for ix in to_remeasure {
                self.list.remeasure_items(ix..ix + 1);
            }
            self.schedule_report(cx);
        }
        cx.notify();
    }

    /// A new snapshot of Core's state: repaint rows whose extra lines changed,
    /// and measure them again; the reader's place is kept.
    fn state_changed(&mut self, cx: &mut Context<Self>) {
        let state = self.store.read(cx).state().clone();
        let seen = chrome_fingerprint(&state, self.model.key.room_id());
        let mut notify = false;
        if !self.profiles_seen.shares_snapshot(&state.profile.users) {
            self.profiles_seen = state.profile.users.clone();
            notify = true;
        }
        if !self
            .presence_seen
            .shares_snapshot(&state.live_signals.presence)
        {
            self.presence_seen = state.live_signals.presence.clone();
            notify = true;
        }
        let send_admitted = state.conversation_access().send_admitted;
        let send_admitted_changed = send_admitted != self.send_admitted_seen;
        if send_admitted_changed {
            self.send_admitted_seen = send_admitted;
            notify = true;
        }
        self.sync_read_marker(cx);
        // Receipts arrive through state snapshots, independently of item diffs.
        // Only adding/removing the readers can change the strip height.
        let rooms = &state.live_signals.rooms;
        let previous = std::mem::replace(&mut self.signals_seen, rooms.clone());
        let old_map = row::receipt_map(&previous, &self.model.key);
        let new_map = row::receipt_map(rooms, &self.model.key);
        let signals_changed = !previous.shares_snapshot(rooms) && old_map != new_map;
        if seen == self.chrome_seen && !send_admitted_changed && !signals_changed {
            if notify {
                cx.notify();
            }
            return;
        }
        let (history_changed, gaps_changed) =
            (seen.0 != self.chrome_seen.0, seen.1 != self.chrome_seen.1);
        self.chrome_seen = seen;
        let rows: Vec<usize> = self
            .model
            .items
            .iter()
            .enumerate()
            .filter(|(ix, item)| {
                if signals_changed && let TimelineItemId::Event { event_id } = &item.id {
                    let old = row::receipt_summary(old_map, event_id);
                    let new = row::receipt_summary(new_map, event_id);
                    if old.is_some() != new.is_some() {
                        return true;
                    }
                }
                (history_changed && item.unable_to_decrypt.is_some())
                    || (send_admitted_changed
                        && matches!(item.id, TimelineItemId::Transaction { .. }))
                    || (gaps_changed
                        && self.model.gaps.iter().any(|gap| {
                            gap.before_item_index
                                .min(self.model.items.len().saturating_sub(1))
                                == *ix
                        }))
            })
            .map(|(ix, _)| ix)
            .collect();
        if !rows.is_empty() {
            if !self.follows_tail {
                self.hold_position();
            }
            self.painted.borrow_mut().clear();
            for ix in rows {
                self.list.remeasure_items(ix..ix + 1);
            }
            self.schedule_report(cx);
        }
        cx.notify();
    }

    pub fn key(&self) -> &TimelineKey {
        &self.model.key
    }

    pub fn items(&self) -> &[TimelineItem] {
        &self.model.items
    }

    /// What Core lists the readers of `event_id` by.
    pub fn receipt_source(
        &self,
        event_id: &str,
    ) -> Option<koushi_gpui_bridge::protocol::view::ReceiptSourceRef> {
        self.model.receipt_source(event_id)
    }

    /// Older messages were asked for and are not here yet.
    pub fn loads_older(&self) -> bool {
        self.model.back == PaginationState::Paginating
    }

    pub fn list(&self) -> &ListState {
        &self.list
    }

    /// Scrolls to an event and marks it, now or as soon as it is loaded.
    /// False when it is not loaded yet.
    pub fn reveal(&mut self, event_id: &str, cx: &mut Context<Self>) -> bool {
        self.highlighted = Some(event_id.to_owned());
        let Some(ix) = self.model.position(event_id) else {
            self.pending_reveal = true;
            return false;
        };
        self.pending_reveal = false;
        // A target inside a folded run must exist to be scrolled to.
        if let Some(group) = row::notice_group(&self.model.items[ix]).map(|g| g.id.to_owned()) {
            self.set_group_open(&group, true);
        }
        self.list.scroll_to(ListOffset {
            item_ix: ix.saturating_sub(2),
            offset_in_item: px(0.),
        });
        self.schedule_report(cx);
        cx.notify();
        true
    }

    /// Opens or closes one run of notices and measures its rows again; the
    /// row the reader looks at stays where it is.
    pub fn toggle_notice_group(&mut self, group_id: &str, cx: &mut Context<Self>) {
        let open = !self.open_groups.contains(group_id);
        if self.set_group_open(group_id, open) {
            self.schedule_report(cx);
            cx.notify();
        }
    }

    /// False when nothing changed.
    fn set_group_open(&mut self, group_id: &str, open: bool) -> bool {
        if self.open_groups.contains(group_id) == open {
            return false;
        }
        if open {
            self.open_groups.insert(group_id.to_owned());
        } else {
            self.open_groups.remove(group_id);
        }
        let rows: Vec<usize> = self
            .model
            .items
            .iter()
            .enumerate()
            .filter(|(_, item)| row::notice_group(item).is_some_and(|g| g.id == group_id))
            .map(|(ix, _)| ix)
            .collect();
        if let (Some(first), Some(last)) = (rows.first(), rows.last()) {
            if !self.follows_tail {
                self.hold_position();
            }
            self.painted.borrow_mut().clear();
            self.list.remeasure_items(*first..*last + 1);
        }
        true
    }

    pub fn jump_to_latest(&mut self, cx: &mut Context<Self>) {
        let bridge = self.store.read(cx).bridge();
        if self.is_focused() {
            // Closing the anchored view brings the live room back.
            bridge.send(|request_id| {
                CoreCommand::App(AppCommand::CloseFocusedContext { request_id })
            });
            return;
        }
        if !self.model.at_live_end() {
            bridge.return_to_live(self.model.key.clone());
        }
        self.list.scroll_to_end();
        self.highlighted = None;
        self.schedule_report(cx);
        cx.notify();
    }

    pub fn focus_handle(&self) -> &FocusHandle {
        &self.focus
    }

    /// The oldest loaded row: older ones come in as the reader reaches them.
    pub fn jump_to_first(&mut self, cx: &mut Context<Self>) {
        self.list.scroll_to(ListOffset {
            item_ix: 0,
            offset_in_item: px(0.),
        });
        self.user_scrolled = true;
        self.after_layout(cx);
        cx.notify();
    }

    /// False when Core knows no unread message in this window.
    pub fn jump_to_oldest_unread(&mut self, cx: &mut Context<Self>) -> bool {
        let first = self
            .model
            .navigation
            .as_ref()
            .and_then(|n| n.first_unread_display_event_id.clone());
        match first {
            Some(event_id) => {
                self.reveal(&event_id, cx);
                self.user_scrolled = true;
                true
            }
            None => false,
        }
    }

    pub fn page(&mut self, pages: f32, cx: &mut Context<Self>) {
        let height = self.list.viewport_bounds().size.height;
        self.list.scroll_by(height * pages);
        self.user_scrolled = true;
        self.schedule_report(cx);
        cx.notify();
    }

    /// Whether this shows the surroundings of one old event.
    fn is_focused(&self) -> bool {
        matches!(self.model.key.kind, TimelineKind::Focused { .. })
    }

    fn replay(&self, cx: &App) {
        self.store
            .read(cx)
            .bridge()
            .subscribe(self.model.key.clone());
    }

    fn mirror(&mut self, ops: Vec<ListOp>, cx: &mut Context<Self>) {
        if !ops.is_empty() && !self.follows_tail {
            self.hold_position();
        }
        if !ops.is_empty() {
            self.painted.borrow_mut().clear();
            self.preview_rows_changed = true;
        }
        for op in ops {
            match op {
                ListOp::Reset(count) => self.list.reset_with_uniform_height(count, ROW_ESTIMATE),
                ListOp::Splice { old, new } => {
                    self.list.splice(old, new);
                    if new > 0 {
                        // Changes the shared list; rows with a known height keep it.
                        let _ = self.list.clone().with_uniform_item_height(ROW_ESTIMATE);
                    }
                }
                ListOp::Remeasure(range) => self.list.remeasure_items(range),
            }
        }
        self.sync_follow_mode(cx);
        if self.pending_reveal
            && let Some(event_id) = self.highlighted.clone()
        {
            self.reveal(&event_id, cx);
        }
        let first = self.list.logical_scroll_top().item_ix;
        self.visible = first..first + self.visible.len();
        if self.model.needs_replay {
            self.model.needs_replay = false;
            self.replay(cx);
        }
        self.schedule_report(cx);
        cx.notify();
    }

    /// The end of the window is not the end of the room while newer rows are
    /// left out, so rows appended there must not pull the reader down.
    fn sync_follow_mode(&mut self, cx: &App) {
        let follow = self.model.at_live_end() && !self.is_focused();
        if follow == self.follows_tail {
            return;
        }
        if !follow && !self.is_focused() && self.is_at_bottom() {
            // Rows of a hidden window are never measured, so nothing tells Core
            // that the reader rests at the end and it pages away from it. This
            // brings the end back without claiming that anything was read.
            self.store
                .read(cx)
                .bridge()
                .return_to_live(self.model.key.clone());
            return;
        }
        self.follows_tail = follow;
        let top = self.list.logical_scroll_top();
        self.list.set_follow_mode(if follow {
            FollowMode::Tail
        } else {
            FollowMode::Normal
        });
        // Turning the mode on also starts following; go back to where we were.
        if top.item_ix < self.model.items.len() {
            self.list.scroll_to(top);
        }
    }

    /// The rows on screen in the last frame, in order. `ListState` cannot tell:
    /// it knows no item bounds while it rests at its end.
    fn on_screen(&self) -> Vec<(usize, Bounds<Pixels>)> {
        let viewport = self.list.viewport_bounds();
        let mut rows: Vec<_> = self
            .painted
            .borrow()
            .iter()
            .filter(|(_, b)| {
                b.bottom() > viewport.top() && b.top() < viewport.bottom() && b.size.height > px(0.)
            })
            .copied()
            .collect();
        rows.sort_by_key(|(ix, _)| *ix);
        rows.dedup_by_key(|(ix, _)| *ix);
        rows
    }

    /// A list resting at its end has no position of its own and would stay at
    /// the end; pin it to the first row on screen instead.
    fn hold_position(&self) {
        if self.list.logical_scroll_top().item_ix < self.list.item_count() {
            return;
        }
        let top = self.list.viewport_bounds().top();
        let first = self.on_screen().first().copied();
        if let Some((item_ix, bounds)) = first {
            self.list.scroll_to(ListOffset {
                item_ix,
                offset_in_item: (top - bounds.top()).max(px(0.)),
            });
        }
    }

    /// A row outside `rows`, or one whose message lost its file, does not keep a
    /// player: it stops and lets go of its file. `rows` is what is on screen
    /// where that is known, since nothing plays without a control in view.
    fn release_players(&mut self, rows: std::ops::Range<usize>, cx: &mut Context<Self>) {
        let kept: std::collections::HashSet<String> = self
            .model
            .items
            .get(rows)
            .into_iter()
            .flatten()
            .filter(|item| item.media.is_some())
            .filter_map(|item| match &item.id {
                TimelineItemId::Event { event_id } => Some(event_id.clone()),
                _ => None,
            })
            .collect();
        let owner = cx.entity_id();
        let released = self
            .media
            .update(cx, |media, _| media.players.retain(owner, &kept));
        if released {
            self.media.update(cx, |_, cx| cx.notify());
        }
    }

    fn after_layout(&mut self, cx: &mut Context<Self>) {
        if !self.model.loaded {
            return;
        }
        self.page_near_edge(cx);
        self.schedule_report(cx);
    }

    /// Asks Core for the next page once the reader is near an end of the rows.
    fn page_near_edge(&mut self, cx: &mut Context<Self>) {
        let bridge = self.store.read(cx).bridge();
        if self.visible.start < PREFETCH_ROWS && self.model.back == PaginationState::Idle {
            // Marked here so one scroll gesture cannot ask twice before Core
            // answers with its own state.
            self.model.back = PaginationState::Paginating;
            bridge.paginate(self.model.key.clone(), PaginationDirection::Backward);
        }
        // A room window moves with the viewport reports; only a focused timeline
        // is paged forward.
        if self.is_focused()
            && self.visible.end + PREFETCH_ROWS > self.model.items.len()
            && self.model.forward == PaginationState::Idle
        {
            self.model.forward = PaginationState::Paginating;
            bridge.paginate(self.model.key.clone(), PaginationDirection::Forward);
        }
    }

    /// Whether the pane is part of the window's layout. A covered pane reports
    /// no viewport and waits for no link preview; it asks anew when it is drawn.
    pub fn set_pane_drawn(&mut self, drawn: bool, cx: &mut Context<Self>) {
        if self.pane_drawn == drawn {
            return;
        }
        self.pane_drawn = drawn;
        if !drawn {
            self.painted.borrow_mut().clear();
            self.report = None;
            self.last_report = None;
            self.visible = 0..0;
            self.unmeasured = true;
            if !self.previews_requested.is_empty() {
                self.previews_requested.clear();
                let key = self.model.key.clone();
                self.store.read(cx).bridge().send(|request_id| {
                    CoreCommand::Timeline(TimelineCommand::CancelLinkPreviews { request_id, key })
                });
            }
        }
    }

    /// The first and last event last reported to Core as on screen.
    #[cfg(feature = "local-qa")]
    pub fn reported_rows(&self) -> Option<(Option<&str>, Option<&str>)> {
        self.last_report.as_ref().map(|report| {
            (
                report.first_visible_event_id.as_deref(),
                report.last_visible_event_id.as_deref(),
            )
        })
    }

    /// The events whose link previews were asked for and are awaited.
    #[cfg(feature = "local-qa")]
    pub fn awaited_previews(&self) -> Vec<&str> {
        self.previews_requested.iter().map(String::as_str).collect()
    }

    /// Tells Core which rows are on screen, once the list settles. Core derives
    /// read receipts and the display window from it.
    fn schedule_report(&mut self, cx: &mut Context<Self>) {
        // Not restarted by later changes: Core moves its window by these reports,
        // so they must keep coming during a long scroll.
        if !self.pane_drawn || self.report.is_some() {
            return;
        }
        self.report = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(VIEWPORT_REPORT_DELAY).await;
            let _ = this.update(cx, |this, cx| {
                this.report = None;
                this.report_viewport(cx);
            });
        }));
    }

    fn report_viewport(&mut self, cx: &mut Context<Self>) {
        if !self.pane_drawn {
            return;
        }
        let height = self.list.viewport_bounds().size.height;
        if !self.model.loaded || height <= px(0.) {
            self.unmeasured = true;
            return;
        }
        // The scroll handler only runs on wheel input; appended rows and
        // programmatic jumps are measured here.
        let on_screen = self.on_screen();
        let first = on_screen.first().map(|(ix, _)| *ix);
        let last = on_screen.last().map(|(ix, _)| *ix);
        let (Some(first), Some(last)) = (first, last) else {
            self.unmeasured = true;
            return;
        };
        let range_changed = self.visible != (first..last + 1);
        if range_changed {
            // Rows ask for their pictures only while inside the viewport.
            self.visible = first..last + 1;
            cx.notify();
        }
        self.release_players(self.visible.clone(), cx);
        if std::mem::take(&mut self.page_after_report) {
            self.page_near_edge(cx);
        }
        let event_id = |item: &TimelineItem| match &item.id {
            TimelineItemId::Event { event_id } => Some(event_id.clone()),
            _ => None,
        };
        let rows: Vec<&TimelineItem> = self.model.items[first..=last]
            .iter()
            .filter(|item| !row::is_folded(item, self.group_is_open(item)))
            .collect();
        let at_bottom = self.is_at_bottom();
        let fits = first == 0 && at_bottom && self.model.back == PaginationState::EndReached;
        let observation = TimelineViewportObservation {
            display_window_revision: self
                .model
                .navigation
                .as_ref()
                .and_then(|n| n.display_window.as_ref())
                .map(|w| w.revision),
            first_visible_event_id: rows.iter().copied().find_map(event_id),
            last_visible_event_id: rows.iter().rev().copied().find_map(event_id),
            at_bottom,
            bottom_arrival: match (fits, self.user_scrolled) {
                (true, _) => TimelineBottomArrival::ContentFits,
                (_, true) => TimelineBottomArrival::User,
                _ => TimelineBottomArrival::Programmatic,
            },
            ..Default::default()
        };
        let observation_changed = self.last_report.as_ref() != Some(&observation);
        let rows_changed = std::mem::take(&mut self.preview_rows_changed);
        if observation_changed || range_changed || rows_changed {
            self.request_previews(first, last, cx);
        }
        if observation_changed {
            self.last_report = Some(observation.clone());
            let key = self.model.key.clone();
            self.store.read(cx).bridge().send(|request_id| {
                CoreCommand::Timeline(TimelineCommand::ObserveViewport {
                    request_id,
                    key,
                    observation,
                })
            });
        }
        let back = self.model.back;
        // A window that is not full yet keeps loading without user input.
        if first < PREFETCH_ROWS && back == PaginationState::Idle {
            self.after_layout(cx);
        }
    }

    /// Link previews are fetched for the rows on screen only.
    fn request_previews(&mut self, first: usize, last: usize, cx: &mut Context<Self>) {
        row::link_preview::settled(&self.model.items, &mut self.previews_requested);
        let plan = {
            let visible: Vec<&TimelineItem> = self.model.items[first..=last]
                .iter()
                .filter(|item| !row::is_folded(item, self.group_is_open(item)))
                .collect();
            row::link_preview::plan(&visible, &self.model.items, &self.previews_requested)
        };
        if plan.cancel {
            self.previews_requested.clear();
        }
        let bridge = self.store.read(cx).bridge();
        if plan.cancel {
            let key = self.model.key.clone();
            bridge.send(|request_id| {
                CoreCommand::Timeline(TimelineCommand::CancelLinkPreviews { request_id, key })
            });
        }
        for event_id in plan.load {
            let key = self.model.key.clone();
            self.previews_requested.insert(event_id.clone());
            bridge.send(|request_id| {
                CoreCommand::Timeline(TimelineCommand::LoadLinkPreviews {
                    request_id,
                    key,
                    event_id,
                })
            });
        }
    }

    fn group_is_open(&self, item: &TimelineItem) -> bool {
        row::notice_group(item).is_some_and(|g| self.open_groups.contains(g.id))
    }

    fn is_at_bottom(&self) -> bool {
        self.list.is_following_tail()
            || self.list.logical_scroll_top().item_ix >= self.model.items.len()
    }

    fn render_row(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let Some(item) = self.model.items.get(ix) else {
            return Empty.into_any_element();
        };
        let group_open = self.group_is_open(item);
        let content = if item.is_hidden || row::is_folded(item, group_open) {
            Empty.into_any_element()
        } else {
            self.render_row_content(ix, item, group_open, window, cx)
        };
        // Missing history sits above the row that follows it, whatever that
        // row draws.
        let last = self.model.items.len().saturating_sub(1);
        let gap = self
            .model
            .gaps
            .iter()
            .any(|gap| gap.before_item_index.min(last) == ix)
            .then(|| {
                let failed =
                    row::bars::repair_failed(&self.store.read(cx).state().timeline.continuity);
                row::bars::gap(
                    format!("gap-{ix}"),
                    failed,
                    &self.store,
                    self.model.key.room_id().to_owned(),
                    cx,
                )
            })
            .filter(|_| matches!(self.model.key.kind, TimelineKind::Room { .. }));
        let painted = self.painted.clone();
        div()
            .relative()
            .w_full()
            .children(gap)
            .child(content)
            .child(
                canvas(
                    move |bounds, _, _| painted.borrow_mut().push((ix, bounds)),
                    |_, _, _, _| {},
                )
                .absolute()
                .size_full(),
            )
            .into_any_element()
    }

    fn render_row_content(
        &self,
        ix: usize,
        item: &TimelineItem,
        group_open: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let after_read_marker = ix
            .checked_sub(1)
            .is_some_and(|prev| self.read_marker_ix == Some(prev));
        let continues_group = !after_read_marker
            && ix
                .checked_sub(1)
                .and_then(|ix| self.model.items.get(ix))
                .is_some_and(|previous| row::continues(previous, item));
        let highlighted = matches!((&item.id, &self.highlighted),
            (TimelineItemId::Event { event_id }, Some(id)) if event_id == id);
        let first_unread = self
            .model
            .navigation
            .as_ref()
            .and_then(|n| n.first_unread_display_event_id.as_deref());
        let unread_divider = matches!(&item.id, TimelineItemId::Event { event_id }
            if first_unread == Some(event_id.as_str()));
        let read_marker = self.read_marker_ix == Some(ix);
        let in_thread = matches!(self.model.key.kind, TimelineKind::Thread { .. });
        // A reply to a thread in the room's timeline names the thread's root.
        let root = item
            .thread_root
            .as_deref()
            .filter(|_| !in_thread)
            .and_then(|root| self.model.event_item(root))
            .cloned();
        let quoted_file = item
            .reply_quote
            .as_ref()
            .filter(|quote| quote.media.is_some())
            .and_then(|quote| self.model.event_item(&quote.event_id))
            .and_then(|candidate| candidate.media.as_ref())
            .map(|media| row::QuotedFile {
                filename: media.filename.clone(),
                size: media.size,
                encrypted: media.source.encrypted,
            });
        let upload = match &item.id {
            TimelineItemId::Transaction { transaction_id } => {
                self.model.upload_progress.get(transaction_id).copied()
            }
            _ => None,
        };
        let on_screen = self.visible.contains(&ix);
        let props = row::RowProps {
            item: item.clone(),
            continues_group,
            in_thread,
            root,
            highlighted,
            unread_divider,
            read_marker,
            group_open,
            key: self.model.key.clone(),
            view: cx.entity(),
            store: self.store.clone(),
            media: self.media.clone(),
            on_screen,
            quoted_file,
            upload,
        };
        row::render(props, window, cx)
    }
}

impl Render for TimelineView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.painted.borrow_mut().clear();
        if std::mem::take(&mut self.unmeasured) {
            self.schedule_report(cx);
        }
        if self.moved_by_bar.take() {
            self.user_scrolled = true;
            self.page_after_report = true;
            self.schedule_report(cx);
        }
        let newer = self
            .model
            .navigation
            .as_ref()
            .map_or(0, |n| n.newer_event_count);
        let can_jump = self.model.loaded
            && (self.is_focused() || !self.is_at_bottom() || !self.model.at_live_end());
        let unsent = self
            .model
            .navigation
            .as_ref()
            .map(|n| {
                row::bars::unsent(
                    &n.pending_send_transactions,
                    self.store
                        .read(cx)
                        .state()
                        .conversation_access()
                        .send_admitted,
                )
            })
            .unwrap_or_default();
        let read_state = self
            .model
            .navigation
            .as_ref()
            .and_then(|n| row::bars::read_state_status(n.read_state_sync));
        let key_request_toast = self
            .key_request_toast
            .map(|_| t("timeline.keyRequestToast"));
        let paginating_top =
            self.model.back == PaginationState::Paginating && self.visible.start == 0;
        let status = |text: SharedString| {
            div()
                .absolute()
                .inset_0()
                .flex()
                .items_center()
                .justify_center()
                .text_color(cx.theme().muted_foreground)
                .child(text)
        };
        v_flex()
            .id("timeline")
            .track_focus(&self.focus)
            .relative()
            .flex_1()
            .min_h_0()
            .min_w_0()
            .w_full()
            .child(
                list(
                    self.list.clone(),
                    cx.processor(|this, ix, window, cx| this.render_row(ix, window, cx)),
                )
                .size_full()
                .pt_2()
                // Room for the bar, so the last row is not covered by it.
                .pb(if unsent.is_empty() { px(8.) } else { px(56.) }),
            )
            .vertical_scrollbar(&Scrolled {
                list: self.list.clone(),
                moved: self.moved_by_bar.clone(),
            })
            .when(
                paginating_top || read_state.is_some() || key_request_toast.is_some(),
                |this| {
                    this.child(
                        v_flex()
                            .absolute()
                            .top_2()
                            .w_full()
                            .px(px(16.))
                            .gap_1()
                            .items_center()
                            .when(paginating_top, |top| top.child(Spinner::new().small()))
                            .when_some(read_state, |top, (text, failed)| {
                                top.child(row::bars::read_state_bar(text, failed, cx))
                            })
                            .when_some(key_request_toast, |top, text| {
                                let theme = cx.theme();
                                top.child(
                                    div()
                                        .id("timeline-key-request-toast")
                                        .debug_selector(|| "key-request-toast".to_owned())
                                        .test_support()
                                        .role(Role::Status)
                                        .aria_label(text.clone())
                                        .max_w_full()
                                        .px(px(10.))
                                        .py(px(4.))
                                        .rounded(px(8.))
                                        .border_1()
                                        .border_color(theme.border)
                                        .bg(theme.background)
                                        .text_xs()
                                        .text_color(theme.foreground)
                                        .child(text.clone())
                                        .test_text(text),
                                )
                            }),
                    )
                },
            )
            .when(!self.model.loaded, |this| {
                this.child(status(t("timeline.loading")))
            })
            .when(self.model.loaded && self.model.items.is_empty(), |this| {
                this.child(status(t(match self.model.key.kind {
                    TimelineKind::Thread { .. } => "timeline.emptyThread",
                    _ => "timeline.emptyRoom",
                })))
            })
            .when(!unsent.is_empty(), |this| {
                let can_write = self
                    .store
                    .read(cx)
                    .state()
                    .conversation_access()
                    .send_admitted;
                this.child(row::bars::unsent_bar(
                    unsent.clone(),
                    can_write,
                    self.store.clone(),
                    self.model.key.clone(),
                    cx,
                ))
            })
            .when(can_jump, |this| {
                let label = if newer > 0 {
                    format!("{} · {newer}", t("timeline.latest"))
                } else {
                    t("timeline.latest").to_string()
                };
                this.child(
                    div()
                        .absolute()
                        .bottom(if unsent.is_empty() { px(12.) } else { px(60.) })
                        .right_4()
                        .occlude()
                        .child(
                            Button::new("jump-to-latest")
                                .small()
                                .icon(IconName::ArrowDown)
                                .label(label)
                                .on_click(cx.listener(|this, _, _, cx| this.jump_to_latest(cx))),
                        ),
                )
            })
    }
}
