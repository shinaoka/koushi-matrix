//! A scrolling timeline (room or thread) over Core's bounded display window.

use std::time::Duration;

use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    component::{
        ActiveTheme as _, IconName, Sizable as _, button::Button, h_flex, spinner::Spinner, v_flex,
    },
    *,
};
use koushi_gpui_bridge::{
    protocol::{
        CoreCommand, PaginationDirection, PaginationState, TimelineBottomArrival, TimelineCommand,
        TimelineItem, TimelineItemId, TimelineKey, TimelineViewportObservation,
    },
    timeline::{ListOp, TimelineModel},
};

use crate::{
    media::MediaCache,
    row::{self, RowEvent},
    store::{Store, StoreEvent},
};

/// Rows left before the edge of the loaded window when the next page is asked for.
const PREFETCH_ROWS: usize = 15;
const VIEWPORT_REPORT_DELAY: Duration = Duration::from_millis(150);

pub struct TimelineView {
    store: Entity<Store>,
    media: Entity<MediaCache>,
    model: TimelineModel,
    list: ListState,
    visible: std::ops::Range<usize>,
    /// The reader moved the list since it opened, so reaching the bottom counts
    /// as reading.
    user_scrolled: bool,
    last_report: Option<TimelineViewportObservation>,
    report: Option<Task<()>>,
    highlighted: Option<String>,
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
        let list = ListState::new(0, ListAlignment::Bottom, px(400.));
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
                    this.after_layout(cx);
                    cx.notify();
                });
            });
        });
        let subscriptions = vec![
            cx.subscribe(&store, |this, _, event, cx| match event {
                StoreEvent::Timeline(event) => {
                    let ops = this.model.apply(event);
                    this.mirror(ops, cx);
                }
                StoreEvent::Lagged => this.replay(cx),
                _ => {}
            }),
            // Media arriving can only change what a row draws, not its height.
            cx.observe(&media, |_, _, cx| cx.notify()),
        ];
        let this = Self {
            store,
            media,
            model: TimelineModel::new(key),
            list,
            visible: 0..0,
            user_scrolled: false,
            last_report: None,
            report: None,
            highlighted: None,
            _subscriptions: subscriptions,
        };
        this.replay(cx);
        this
    }

    pub fn key(&self) -> &TimelineKey {
        &self.model.key
    }

    pub fn items(&self) -> &[TimelineItem] {
        &self.model.items
    }

    pub fn list(&self) -> &ListState {
        &self.list
    }

    /// Scrolls to an event if it is loaded and marks it; false otherwise.
    pub fn reveal(&mut self, event_id: &str, cx: &mut Context<Self>) -> bool {
        let Some(ix) = self.model.position(event_id) else {
            return false;
        };
        self.list.set_follow_mode(FollowMode::Normal);
        self.list.scroll_to(ListOffset {
            item_ix: ix.saturating_sub(2),
            offset_in_item: px(0.),
        });
        self.list.set_follow_mode(FollowMode::Tail);
        self.highlighted = Some(event_id.to_owned());
        cx.notify();
        true
    }

    pub fn jump_to_latest(&mut self, cx: &mut Context<Self>) {
        if !self.model.at_live_end() {
            let key = self.model.key.clone();
            self.store.read(cx).bridge().return_to_live(key);
        }
        self.list.scroll_to_end();
        self.highlighted = None;
        self.schedule_report(cx);
        cx.notify();
    }

    fn replay(&self, cx: &App) {
        self.store
            .read(cx)
            .bridge()
            .subscribe(self.model.key.clone());
    }

    fn mirror(&mut self, ops: Vec<ListOp>, cx: &mut Context<Self>) {
        for op in ops {
            match op {
                ListOp::Reset(count) => self.list.reset(count),
                ListOp::Splice { old, new } => self.list.splice(old, new),
                ListOp::Remeasure(range) => self.list.remeasure_items(range),
            }
        }
        if self.model.needs_replay {
            self.model.needs_replay = false;
            self.replay(cx);
        }
        self.schedule_report(cx);
        cx.notify();
    }

    fn after_layout(&mut self, cx: &mut Context<Self>) {
        if !self.model.loaded {
            return;
        }
        let bridge = self.store.read(cx).bridge();
        if self.visible.start < PREFETCH_ROWS && self.model.back == PaginationState::Idle {
            // Marked here so one scroll gesture cannot ask twice before Core
            // answers with its own state.
            self.model.back = PaginationState::Paginating;
            bridge.paginate(self.model.key.clone(), PaginationDirection::Backward);
        }
        if !self.model.at_live_end()
            && self.visible.end + PREFETCH_ROWS > self.model.items.len()
            && self.model.forward == PaginationState::Idle
        {
            self.model.forward = PaginationState::Paginating;
            bridge.paginate(self.model.key.clone(), PaginationDirection::Forward);
        }
        self.schedule_report(cx);
    }

    /// Tells Core which rows are on screen, once the list settles. Core derives
    /// read receipts and the display window from it.
    fn schedule_report(&mut self, cx: &mut Context<Self>) {
        self.report = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(VIEWPORT_REPORT_DELAY).await;
            let _ = this.update(cx, |this, cx| this.report_viewport(cx));
        }));
    }

    fn report_viewport(&mut self, cx: &mut Context<Self>) {
        let height = self.list.viewport_bounds().size.height;
        if !self.model.loaded || height <= px(0.) {
            return;
        }
        // The scroll handler only runs on wheel input; appended rows and
        // programmatic jumps are measured here.
        let count = self.model.items.len();
        let top = self.list.viewport_bounds().top();
        let on_screen = |ix: &usize| {
            self.list.bounds_for_item(*ix).is_some_and(|b| {
                b.bottom() > top && b.top() < top + height && b.size.height > px(0.)
            })
        };
        let first = (0..count).find(on_screen);
        let last = (0..count).rev().find(on_screen);
        let (Some(first), Some(last)) = (first, last) else {
            return;
        };
        self.visible = first..last + 1;
        let event_id = |item: &TimelineItem| match &item.id {
            TimelineItemId::Event { event_id } => Some(event_id.clone()),
            _ => None,
        };
        let rows = &self.model.items[first..=last];
        let at_bottom = self.is_at_bottom();
        let fits = first == 0 && at_bottom && self.model.back == PaginationState::EndReached;
        let observation = TimelineViewportObservation {
            display_window_revision: self
                .model
                .navigation
                .as_ref()
                .and_then(|n| n.display_window.as_ref())
                .map(|w| w.revision),
            first_visible_event_id: rows.iter().find_map(event_id),
            last_visible_event_id: rows.iter().rev().find_map(event_id),
            at_bottom,
            bottom_arrival: match (fits, self.user_scrolled) {
                (true, _) => TimelineBottomArrival::ContentFits,
                (_, true) => TimelineBottomArrival::User,
                _ => TimelineBottomArrival::Programmatic,
            },
            ..Default::default()
        };
        if self.last_report.as_ref() != Some(&observation) {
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
        let back = self.model.back.clone();
        // A window that is not full yet keeps loading without user input.
        if first < PREFETCH_ROWS && back == PaginationState::Idle {
            self.after_layout(cx);
        }
    }

    fn is_at_bottom(&self) -> bool {
        self.list.is_following_tail()
            || self.list.logical_scroll_top().item_ix >= self.model.items.len()
    }

    fn render_row(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let Some(item) = self.model.items.get(ix) else {
            return Empty.into_any_element();
        };
        let previous = ix.checked_sub(1).and_then(|ix| self.model.items.get(ix));
        let highlighted = matches!((&item.id, &self.highlighted),
            (TimelineItemId::Event { event_id }, Some(id)) if event_id == id);
        let first_unread = self
            .model
            .navigation
            .as_ref()
            .and_then(|n| n.first_unread_display_event_id.as_deref());
        let unread_divider = matches!(&item.id, TimelineItemId::Event { event_id }
            if first_unread == Some(event_id.as_str()));
        let props = row::RowProps {
            item: item.clone(),
            previous: previous.cloned(),
            in_thread: matches!(
                self.model.key.kind,
                koushi_gpui_bridge::protocol::TimelineKind::Thread { .. }
            ),
            highlighted,
            unread_divider,
            view: cx.entity(),
            store: self.store.clone(),
            media: self.media.clone(),
        };
        row::render(props, window, cx)
    }
}

impl Render for TimelineView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let newer = self
            .model
            .navigation
            .as_ref()
            .map_or(0, |n| n.newer_event_count);
        let can_jump = self.model.loaded && (!self.is_at_bottom() || !self.model.at_live_end());
        let status = |text: &'static str| {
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
                .py_2(),
            )
            .when(
                self.model.back == PaginationState::Paginating && self.visible.start == 0,
                |this| {
                    this.child(
                        h_flex()
                            .absolute()
                            .top_2()
                            .w_full()
                            .justify_center()
                            .child(Spinner::new().small()),
                    )
                },
            )
            .when(!self.model.loaded, |this| {
                this.child(status("Loading messages…"))
            })
            .when(self.model.loaded && self.model.items.is_empty(), |this| {
                this.child(status("No messages yet"))
            })
            .when(can_jump, |this| {
                let label = if newer > 0 {
                    format!("{newer} new")
                } else {
                    "Latest".to_owned()
                };
                this.child(
                    div().absolute().bottom_3().right_4().child(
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
