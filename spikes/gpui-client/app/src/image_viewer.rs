//! A full-size picture in a dialog, as in the shipped client
//! (`mediaViewer.tsx`): previous and next through the room's pictures in the
//! order of Core's media gallery, older media loaded at the old end, zoom and
//! pan. Escape or a click outside closes it. A video is shown here too, and
//! played in place where this system can (`player`): the viewer owns its
//! player, which goes when the video is paged away or the viewer closes.

use std::{
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

use gpui_kit::base::TestTextExt as _;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    component::{
        ActiveTheme as _, Disableable as _, Icon, IconName, Sizable as _, WindowExt as _,
        button::{Button, ButtonVariants as _},
        h_flex,
        popover::{Popover, PopoverState},
        spinner::Spinner,
        v_flex,
    },
    *,
};
use koushi_gpui_bridge::{
    protocol::{AccountKey, CoreCommand, TimelineCommand, TimelineItemId, TimelineKey},
    state::{MediaGalleryPagination, TimelineMediaGalleryItem, TimelineMediaKind},
};

use crate::i18n::{t, tf};
use crate::media::{ImageStore, MediaCache, MediaState, SaveState, Variant};
use crate::player::{self, Kind, Player};
use crate::store::Store;
use crate::timeline_view::TimelineView;

pub const ZOOM_MIN: f32 = 0.5;
pub const ZOOM_MAX: f32 = 3.;
const ZOOM_STEP: f32 = 0.25;
/// One arrow key press moves the picture this far; with Shift, four times.
const PAN_KEY: f32 = 24.;
/// A horizontal swipe on a fitted picture changes it after this much travel,
/// or a quarter of the stage when that is less. A burst ends after a pause.
const SWIPE: f32 = 80.;
const SWIPE_PAUSE: Duration = Duration::from_millis(250);
/// Older media are asked for when the picture is this close to the old end.
const NEAR_OLDEST: usize = 2;
/// The picture shown and its two neighbours at most.
const KEPT_PICTURES: usize = 3;

/// Whether the viewer shows this kind of media: pictures, and videos where this
/// system plays them here; files and audio are not.
fn is_picture(item: &TimelineMediaGalleryItem) -> bool {
    match item.media.kind {
        TimelineMediaKind::Image | TimelineMediaKind::Sticker => true,
        TimelineMediaKind::Video => player::supported(),
        _ => false,
    }
}

/// The place of a picture among the pictures of the gallery, counted from 0
/// at the newest, and how many there are.
pub fn position(items: &[TimelineMediaGalleryItem], event_id: &str) -> Option<(usize, usize)> {
    let count = items.iter().filter(|item| is_picture(item)).count();
    let ix = items
        .iter()
        .filter(|item| is_picture(item))
        .position(|item| item.event_id == event_id)?;
    Some((ix, count))
}

/// The picture `delta` places from `event_id` in the gallery's order; `None`
/// past either end, which does not wrap.
pub fn step(items: &[TimelineMediaGalleryItem], event_id: &str, delta: isize) -> Option<String> {
    let (ix, _) = position(items, event_id)?;
    let to = usize::try_from(ix as isize + delta).ok()?;
    items
        .iter()
        .filter(|item| is_picture(item))
        .nth(to)
        .map(|item| item.event_id.clone())
}

/// The newest picture, or the oldest.
fn edge(items: &[TimelineMediaGalleryItem], oldest: bool) -> Option<String> {
    let mut pictures = items.iter().filter(|item| is_picture(item));
    if oldest {
        pictures.next_back()
    } else {
        pictures.next()
    }
    .map(|item| item.event_id.clone())
}

/// Decides when older media are asked for: once for a standing request, so
/// that redraws and state updates do not repeat it.
#[derive(Default)]
pub struct Paging {
    asked: bool,
    seen: usize,
    /// Answers in a row that brought no media.
    barren: u8,
}

/// Pages without media that are read on before the reader has to move again:
/// a room of mostly text is not fetched whole behind one picture.
const MAX_BARREN: u8 = 5;

impl Paging {
    /// Whether to send a request now. Core coalesces too, but a request that
    /// is standing is not sent again; a new page, or an answer of any kind,
    /// lets the next one go.
    pub fn wanted(
        &mut self,
        near_oldest: bool,
        pagination: MediaGalleryPagination,
        count: usize,
    ) -> bool {
        if pagination != MediaGalleryPagination::Idle || count != self.seen {
            if count != self.seen {
                self.barren = 0;
            } else if self.asked {
                self.barren = self.barren.saturating_add(1);
            }
            self.asked = false;
            self.seen = count;
        }
        let ask = pagination == MediaGalleryPagination::Idle
            && near_oldest
            && !self.asked
            && self.barren < MAX_BARREN;
        self.asked |= ask;
        ask
    }
}

impl Paging {
    /// The reader moved: worth looking further again.
    pub fn moved(&mut self) {
        self.barren = 0;
    }
}

/// Whether the picture at `ix` of `count` is near enough to the old end.
pub fn near_oldest(ix: usize, count: usize) -> bool {
    ix + NEAR_OLDEST >= count
}

/// Zoom and pan of the picture shown; sizes are in pixels. A scale of 1 is the
/// picture fitted into the stage. The picture may only move by what overflows
/// the stage, so it always covers it once larger, and never leaves it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Zoom {
    scale: f32,
    pan: (f32, f32),
}

impl Zoom {
    pub const FIT: Self = Self {
        scale: 1.,
        pan: (0., 0.),
    };

    pub fn scale(&self) -> f32 {
        self.scale
    }

    pub fn pan(&self) -> (f32, f32) {
        self.pan
    }

    /// How far the scaled picture overflows the stage, each way from the middle.
    pub fn limits(&self, picture: (f32, f32), stage: (f32, f32)) -> (f32, f32) {
        (
            ((picture.0 * self.scale - stage.0) / 2.).max(0.),
            ((picture.1 * self.scale - stage.1) / 2.).max(0.),
        )
    }

    pub fn clamp(&mut self, picture: (f32, f32), stage: (f32, f32)) {
        let (x, y) = self.limits(picture, stage);
        self.pan = (self.pan.0.clamp(-x, x), self.pan.1.clamp(-y, y));
    }

    pub fn can_pan(&self, picture: (f32, f32), stage: (f32, f32)) -> bool {
        let (x, y) = self.limits(picture, stage);
        x > 0. || y > 0.
    }

    fn set_scale(&mut self, scale: f32, picture: (f32, f32), stage: (f32, f32)) {
        self.scale = ((scale * 100.).round() / 100.).clamp(ZOOM_MIN, ZOOM_MAX);
        self.clamp(picture, stage);
    }

    /// One button or key step in or out.
    pub fn step(&mut self, steps: f32, picture: (f32, f32), stage: (f32, f32)) {
        self.set_scale(self.scale + steps * ZOOM_STEP, picture, stage);
    }

    /// A pinch or a wheel: `factor` of 1.1 is ten percent larger.
    pub fn by_factor(&mut self, factor: f32, picture: (f32, f32), stage: (f32, f32)) {
        if factor.is_finite() && factor > 0. {
            self.set_scale(self.scale * factor, picture, stage);
        }
    }

    /// Moves the picture; whether it moved.
    pub fn pan_by(&mut self, dx: f32, dy: f32, picture: (f32, f32), stage: (f32, f32)) -> bool {
        let before = self.pan;
        self.pan = (before.0 + dx, before.1 + dy);
        self.clamp(picture, stage);
        self.pan != before
    }

    /// Puts the picture at `pan`, held inside the stage.
    pub fn pan_to(&mut self, pan: (f32, f32), picture: (f32, f32), stage: (f32, f32)) {
        self.pan = pan;
        self.clamp(picture, stage);
    }
}

/// The picture a viewer opens on, and what is known of it when Core's gallery
/// does not list it.
#[derive(Clone)]
pub struct Picture {
    pub event_id: String,
    pub filename: String,
    pub size: Option<u64>,
    pub dimensions: Option<(u64, u64)>,
    pub encrypted: bool,
}

#[derive(Clone, Copy, Default)]
struct Layout {
    stage: (f32, f32),
    picture: (f32, f32),
}

struct Drag {
    from: Point<Pixels>,
    pan: (f32, f32),
}

pub struct Viewer {
    store: Entity<Store>,
    media: Entity<MediaCache>,
    room_id: String,
    account: Option<AccountKey>,
    /// The picture on screen, and what was known of it at the start.
    current: String,
    opened: Picture,
    zoom: Zoom,
    layout: Layout,
    drag: Option<Drag>,
    swipe: (f32, Option<Instant>),
    paging: Paging,
    older_requests: usize,
    /// Pictures drawn through `images`, to free the ones left behind.
    drawn: Vec<String>,
    showing: Option<PathBuf>,
    /// The item shown is a video, as last known: the gallery may not list it
    /// yet, or no longer.
    video: bool,
    /// The gallery has listed the item shown.
    was_listed: bool,
    /// The video to start as soon as it is there: the one the reader pressed
    /// play on, not one paged to.
    autoplay: Option<String>,
    /// The player of the video shown, and the event it plays.
    player: Option<(String, Entity<Player>)>,
    /// What was last drawn is a video with a player.
    video_shown: bool,
    /// Holds only the pictures near this one, so closing the viewer frees them.
    images: Entity<ImageStore>,
    /// The timeline the viewer opened from, if any, used to offer per-message
    /// actions (forward, view source, remove) for whichever item is displayed.
    timeline: Option<Entity<TimelineView>>,
    focus: FocusHandle,
    _subscriptions: Vec<Subscription>,
}

impl Viewer {
    pub fn new(
        store: Entity<Store>,
        media: Entity<MediaCache>,
        room_id: String,
        account: Option<AccountKey>,
        picture: Picture,
        cx: &mut Context<Self>,
    ) -> Self {
        let subscriptions = vec![
            cx.observe(&media, |_, _, cx| cx.notify()),
            cx.observe(&store, |this, _, cx| {
                this.older(cx);
                cx.notify();
            }),
        ];
        let mut this = Self {
            images: ImageStore::new(KEPT_PICTURES, cx),
            timeline: None,
            focus: cx.focus_handle(),
            store,
            media,
            room_id,
            account,
            current: picture.event_id.clone(),
            opened: picture,
            zoom: Zoom::FIT,
            layout: Layout::default(),
            drag: None,
            swipe: (0., None),
            paging: Paging::default(),
            older_requests: 0,
            drawn: Vec::new(),
            showing: None,
            video: false,
            was_listed: false,
            autoplay: None,
            player: None,
            video_shown: false,
            _subscriptions: subscriptions,
        };
        this.older(cx);
        this
    }

    /// Associates the viewer with the timeline it was opened from so the
    /// footer action menu can offer forward, view source, and remove.
    pub fn with_timeline(mut self, timeline: Entity<TimelineView>) -> Self {
        self.timeline = Some(timeline);
        self
    }

    /// The event of the picture shown, and its file once it is there.
    pub fn showing(&self) -> (&str, Option<&Path>) {
        (&self.current, self.showing.as_deref())
    }

    pub fn zoom(&self) -> Zoom {
        self.zoom
    }

    /// The item opened is a video that the reader pressed play on: it plays as
    /// soon as it is there. Videos paged to afterwards wait to be played.
    pub fn play_when_ready(&mut self) {
        self.video = true;
        self.autoplay = Some(self.opened.event_id.clone());
    }

    /// The player of the video shown, if there is one.
    pub fn player(&self) -> Option<&Entity<Player>> {
        self.player.as_ref().map(|(_, player)| player)
    }

    /// Whether the item shown is a video, and whether it is gone: the gallery
    /// listed it and lists others now.
    fn look(&mut self, state: &koushi_gpui_bridge::state::AppState) -> (bool, bool) {
        let items = self.gallery(state);
        let others = !items.is_empty();
        let kind = items
            .iter()
            .find(|item| item.event_id == self.current)
            .map(|item| item.media.kind);
        match kind {
            Some(kind) => {
                self.video = kind == TimelineMediaKind::Video;
                self.was_listed = true;
                (self.video, false)
            }
            None => (self.video, self.was_listed && others),
        }
    }

    /// How many times older media were asked for.
    pub fn older_requests(&self) -> usize {
        self.older_requests
    }

    /// The gallery of the room, if Core is holding it for the open room.
    fn gallery<'a>(
        &self,
        state: &'a koushi_gpui_bridge::state::AppState,
    ) -> &'a [TimelineMediaGalleryItem] {
        if state.timeline.room_id.as_deref() == Some(self.room_id.as_str()) {
            &state.timeline.media_gallery
        } else {
            &[]
        }
    }

    fn command(&mut self, cx: &mut Context<Self>) {
        let Some(account) = self.account.clone() else {
            return;
        };
        let key = TimelineKey::room(account, self.room_id.clone());
        self.older_requests += 1;
        crate::sidebar::dispatch(&self.store, cx, "load older media", |request_id| {
            CoreCommand::Timeline(TimelineCommand::PaginateMediaGallery { request_id, key })
        });
    }

    /// Asks Core for older media when the reader is near the old end.
    fn older(&mut self, cx: &mut Context<Self>) {
        let state = self.store.read(cx).state().clone();
        let items = self.gallery(&state);
        let Some((ix, count)) = position(items, &self.current) else {
            return;
        };
        let near = near_oldest(ix, count);
        if self
            .paging
            .wanted(near, state.timeline.media_gallery_pagination, count)
        {
            self.command(cx);
        }
    }

    fn retry_older(&mut self, cx: &mut Context<Self>) {
        // A standing request is not sent again; a failed one is.
        self.paging = Paging {
            asked: true,
            ..Paging::default()
        };
        self.command(cx);
    }

    /// Shows `event_id`, fitted, and gives back the pictures that are no
    /// longer a neighbour.
    fn show(&mut self, event_id: String, cx: &mut Context<Self>) {
        if event_id == self.current {
            return;
        }
        self.current = event_id;
        self.zoom = Zoom::FIT;
        self.drag = None;
        self.swipe = (0., None);
        self.showing = None;
        // The video paged away stops and lets go of its file.
        self.player = None;
        self.autoplay = None;
        self.video = false;
        self.was_listed = false;
        let state = self.store.read(cx).state().clone();
        let items = self.gallery(&state);
        let near: Vec<Option<String>> = [-1, 1]
            .map(|delta| step(items, &self.current, delta))
            .into();
        let left: Vec<String> = self
            .drawn
            .iter()
            .filter(|id| **id != self.current && !near.contains(&Some((*id).clone())))
            .cloned()
            .collect();
        for id in &left {
            if let Some(path) = self.media.read(cx).ready_path(id, Variant::Original) {
                self.images
                    .update(cx, |images, cx| images.forget(&path, cx));
            }
        }
        self.drawn.retain(|id| !left.contains(id));
        self.paging.moved();
        self.older(cx);
        cx.notify();
    }

    /// The player of the video shown, made when its file is there. Any player
    /// of a timeline row stops first: only one thing sounds at a time.
    fn video_player(&mut self, path: &Path, filename: &str, cx: &mut Context<Self>) {
        if self
            .player
            .as_ref()
            .is_some_and(|(event_id, _)| *event_id == self.current)
        {
            return;
        }
        self.player = None;
        let hold = self
            .media
            .read(cx)
            .hold(&self.current, Variant::Original)
            .map(|hold| hold as std::sync::Arc<dyn std::any::Any>);
        self.media
            .update(cx, |media, _| media.players.release_all());
        let label = tf("timeline.mediaVideoPlayer", &[("filename", filename)]);
        let Some(player) = Player::create(path, Kind::Video, label, hold, cx) else {
            return;
        };
        if self.autoplay.as_deref() == Some(self.current.as_str()) {
            self.autoplay = None;
            player.update(cx, |player, cx| player.play(cx));
        }
        self.player = Some((self.current.clone(), player));
    }

    fn go(&mut self, delta: isize, cx: &mut Context<Self>) {
        let state = self.store.read(cx).state().clone();
        if let Some(to) = step(self.gallery(&state), &self.current, delta) {
            self.show(to, cx);
        }
    }

    fn go_edge(&mut self, oldest: bool, cx: &mut Context<Self>) {
        let state = self.store.read(cx).state().clone();
        if let Some(to) = edge(self.gallery(&state), oldest) {
            self.show(to, cx);
        }
    }

    fn zoom_step(&mut self, steps: f32, cx: &mut Context<Self>) {
        let Layout { stage, picture } = self.layout;
        self.zoom.step(steps, picture, stage);
        cx.notify();
    }

    fn fit(&mut self, cx: &mut Context<Self>) {
        self.zoom = Zoom::FIT;
        cx.notify();
    }

    fn key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let modifiers = event.keystroke.modifiers;
        if modifiers.control || modifiers.alt || modifiers.platform {
            return;
        }
        // A video takes space and the arrows for itself; with Shift the arrows
        // still page.
        if self.video_shown
            && !modifiers.shift
            && let Some((_, player)) = &self.player
            && matches!(
                event.keystroke.key.as_str(),
                "space" | "left" | "right" | "m"
            )
        {
            let key = event.keystroke.key.clone();
            if key == "space"
                && !self.focus.is_focused(window)
                && !player.focus_handle(cx).is_focused(window)
            {
                // It presses the button that has the focus.
                return;
            }
            player.update(cx, |player, cx| player.key(&key, cx));
            cx.stop_propagation();
            return;
        }
        let Layout { stage, picture } = self.layout;
        let step = PAN_KEY * if modifiers.shift { 4. } else { 1. };
        match event.keystroke.key.as_str() {
            // An arrow pans a zoomed picture; one that cannot move changes it.
            "left" => {
                if !self.zoom.pan_by(step, 0., picture, stage) {
                    self.go(-1, cx);
                }
            }
            "right" => {
                if !self.zoom.pan_by(-step, 0., picture, stage) {
                    self.go(1, cx);
                }
            }
            "up" => {
                self.zoom.pan_by(0., step, picture, stage);
            }
            "down" => {
                self.zoom.pan_by(0., -step, picture, stage);
            }
            "home" => self.go_edge(false, cx),
            "end" => self.go_edge(true, cx),
            "+" | "=" => self.zoom.step(1., picture, stage),
            "-" => self.zoom.step(-1., picture, stage),
            "0" => self.zoom = Zoom::FIT,
            _ => return,
        }
        cx.stop_propagation();
        cx.notify();
    }

    fn scroll(&mut self, event: &ScrollEvent, cx: &mut Context<Self>) {
        let Layout { stage, picture } = self.layout;
        let delta = event.delta.pixel_delta(px(20.));
        let (dx, dy) = (delta.x.as_f32(), delta.y.as_f32());
        if event.modifiers.control || event.modifiers.platform {
            // The wheel with Ctrl or Cmd, and a pinch some platforms send so.
            self.zoom.by_factor(1. - dy / 100., picture, stage);
        } else if self.zoom.can_pan(picture, stage) {
            self.zoom.pan_by(dx, dy, picture, stage);
        } else if dx.abs() > dy.abs() {
            // One swipe is one step: the burst ends after a pause.
            let now = Instant::now();
            let fresh = self.swipe.1.is_none_or(|at| now - at > SWIPE_PAUSE);
            let (travel, done) = if fresh {
                (0., false)
            } else {
                (self.swipe.0, self.swipe.0.is_nan())
            };
            self.swipe = (if done { f32::NAN } else { travel + dx }, Some(now));
            if !done && self.swipe.0.abs() >= SWIPE.min(stage.0 * 0.25) {
                // The fingers moving left bring the next one in.
                let forwards = self.swipe.0 < 0.;
                self.swipe.0 = f32::NAN;
                self.go(if forwards { 1 } else { -1 }, cx);
            }
        } else {
            return;
        }
        cx.stop_propagation();
        cx.notify();
    }

    fn pinch(&mut self, event: &PinchEvent, cx: &mut Context<Self>) {
        let Layout { stage, picture } = self.layout;
        self.zoom.by_factor(1. + event.delta, picture, stage);
        cx.stop_propagation();
        cx.notify();
    }
}

impl Focusable for Viewer {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for Viewer {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let viewport = window.viewport_size();
        let stage = (
            (viewport.width.as_f32() * 0.8).min(1400.),
            (viewport.height.as_f32() * 0.65).min(900.),
        );
        let state = self.store.read(cx).state().clone();
        let (is_video, gone) = self.look(&state);
        let items = self.gallery(&state);
        let listed = items.iter().find(|item| item.event_id == self.current);
        let (filename, size, dimensions, encrypted) = match listed {
            Some(item) => (
                item.media.filename.clone(),
                item.media.size,
                item.media.width.zip(item.media.height),
                item.media.source.encrypted,
            ),
            None => (
                self.opened.filename.clone(),
                self.opened.size,
                self.opened.dimensions,
                self.opened.encrypted,
            ),
        };
        let place = position(items, &self.current);
        let pagination = state.timeline.media_gallery_pagination;
        let at_oldest = place.is_some_and(|(ix, count)| ix + 1 >= count);

        // The picture fitted into the stage, never made larger than it is.
        let dimensions = dimensions.filter(|(w, h)| *w > 0 && *h > 0);
        let picture = dimensions.map_or(stage, |(w, h)| {
            let (w, h) = (w as f32, h as f32);
            let fit = (stage.0 / w).min(stage.1 / h).min(1.);
            (w * fit, h * fit)
        });
        self.layout = Layout { stage, picture };
        self.zoom.clamp(picture, stage);

        let (room_id, event_id) = (self.room_id.clone(), self.current.clone());
        // A video too large to play is not fetched at all.
        let too_large = is_video && !player::fits(size);
        let loaded = if too_large {
            MediaState::Loading
        } else {
            self.media.update(cx, |cache, cx| {
                cache.get(&room_id, &event_id, Variant::Original, cx)
            })
        };
        self.showing = match &loaded {
            MediaState::Ready(path) => Some(path.clone()),
            _ => None,
        };
        if self.showing.is_some() && !self.drawn.contains(&self.current) {
            self.drawn.push(self.current.clone());
        }

        let theme = cx.theme().clone();
        let muted = theme.muted_foreground;
        let (scale, (pan_x, pan_y)) = (self.zoom.scale(), self.zoom.pan());
        let (shown_w, shown_h) = (picture.0 * scale, picture.1 * scale);
        // A player that is not drawn is let go: nothing sounds without its
        // controls. One that is drawn stays, whatever the file cache drops.
        if !is_video || gone {
            self.player = None;
        }
        let playing = self
            .player
            .as_ref()
            .filter(|(event_id, _)| *event_id == self.current)
            .map(|(_, player)| player.clone());
        let loaded_too_large = matches!(loaded, MediaState::TooLarge);
        let body = match loaded {
            _ if playing.is_some() => div()
                .absolute()
                .inset_0()
                .children(playing)
                .into_any_element(),
            _ if is_video && gone => div()
                .size_full()
                .flex()
                .items_center()
                .justify_center()
                .text_color(muted)
                .child(t("timeline.mediaDownloadFailed"))
                .into_any_element(),
            _ if too_large => div()
                .size_full()
                .flex()
                .items_center()
                .justify_center()
                .px_4()
                .text_color(muted)
                .child(t("timeline.mediaPlayerTooLarge"))
                .into_any_element(),
            MediaState::Ready(path) if is_video => {
                self.video_player(&path, &filename, cx);
                match self.player.as_ref().map(|(_, player)| player.clone()) {
                    Some(player) => div().absolute().inset_0().child(player).into_any_element(),
                    None => div()
                        .size_full()
                        .flex()
                        .items_center()
                        .justify_center()
                        .text_color(muted)
                        .child(t("timeline.mediaDownloadFailed"))
                        .into_any_element(),
                }
            }
            MediaState::Loading => div()
                .size_full()
                .flex()
                .items_center()
                .justify_center()
                .child(Spinner::new())
                .into_any_element(),
            MediaState::TooLarge => v_flex()
                .debug_selector(|| "viewer-too-large".to_owned())
                .size_full()
                .items_center()
                .justify_center()
                .px_4()
                .text_color(muted)
                .child(t("timeline.mediaDownloadTooLarge"))
                .into_any_element(),
            MediaState::Failed => {
                let (media, id) = (self.media.clone(), self.current.clone());
                v_flex()
                    .size_full()
                    .items_center()
                    .justify_center()
                    .gap_2()
                    .text_color(muted)
                    .child(t("timeline.mediaDownloadFailed"))
                    .child(
                        div().debug_selector(|| "viewer-retry".to_owned()).child(
                            Button::new("viewer-retry")
                                .outline()
                                .small()
                                .label(t("timeline.mediaDownloadRetry"))
                                .on_click(move |_, _, cx| {
                                    media.update(cx, |m, cx| m.retry(&id, cx))
                                }),
                        ),
                    )
                    .into_any_element()
            }
            MediaState::Ready(path) => div()
                .absolute()
                .left(px((stage.0 - shown_w) / 2. + pan_x))
                .top(px((stage.1 - shown_h) / 2. + pan_y))
                .w(px(shown_w))
                .h(px(shown_h))
                .debug_selector(|| "viewer-image".to_owned())
                .child(
                    img(path)
                        .image_cache(&self.images)
                        .size_full()
                        .object_fit(ObjectFit::Contain),
                )
                .into_any_element(),
        };
        let stage_view = div()
            .id("viewer-stage")
            .relative()
            .overflow_hidden()
            .flex_none()
            .w(px(stage.0))
            .h(px(stage.1))
            .rounded_md()
            .bg(theme.muted)
            .on_scroll(cx.listener(|this, event, _, cx| this.scroll(event, cx)))
            .on_pinch(cx.listener(|this, event, _, cx| this.pinch(event, cx)))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, event: &MouseDownEvent, _, cx| {
                    if event.click_count == 2 {
                        this.fit(cx);
                    }
                    this.drag = Some(Drag {
                        from: event.position,
                        pan: this.zoom.pan(),
                    });
                }),
            )
            .on_mouse_move(cx.listener(|this, event: &MouseMoveEvent, _, cx| {
                let Some(drag) = &this.drag else { return };
                if event.pressed_button != Some(MouseButton::Left) {
                    this.drag = None;
                    return;
                }
                let moved = event.position - drag.from;
                let to = (drag.pan.0 + moved.x.as_f32(), drag.pan.1 + moved.y.as_f32());
                let Layout { stage, picture } = this.layout;
                this.zoom.pan_to(to, picture, stage);
                cx.notify();
            }))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, _, _, _| this.drag = None),
            )
            .on_mouse_up_out(
                MouseButton::Left,
                cx.listener(|this, _, _, _| this.drag = None),
            )
            .child(body);

        let meta = [
            size.map(crate::format::size),
            dimensions.map(|(w, h)| format!("{w}\u{d7}{h}")),
            encrypted.then(|| t("timeline.encryptedMedia").to_string()),
        ]
        .into_iter()
        .flatten()
        .collect::<Vec<_>>()
        .join(" \u{b7} ");
        let header = h_flex()
            .gap_3()
            .items_center()
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .child(
                        div()
                            .text_sm()
                            .font_weight(FontWeight::BOLD)
                            .truncate()
                            .child(filename.clone()),
                    )
                    .when(!meta.is_empty(), |this| {
                        this.child(div().text_xs().text_color(muted).truncate().child(meta))
                    }),
            )
            .children(place.filter(|(_, count)| *count > 1).map(|(ix, count)| {
                div().flex_none().text_sm().text_color(muted).child(tf(
                    "mediaGallery.position",
                    &[
                        ("index", &(ix + 1).to_string()),
                        ("total", &count.to_string()),
                    ],
                ))
            }));

        let button = |id: &'static str, icon: &'static str, label: &'static str| {
            Button::new(id)
                .ghost()
                .small()
                .icon(Icon::empty().path(icon))
                .accessibility_label(t(label))
                .tooltip(t(label))
        };
        self.video_shown = is_video && self.player.is_some();
        let can_zoom = self.showing.is_some() && !is_video;
        let more = place.is_some_and(|(ix, count)| ix + 1 < count);
        let toolbar = h_flex()
            .gap_1()
            .items_center()
            .justify_center()
            .when(place.is_some_and(|(_, count)| count > 1), |this| {
                this.child(
                    button(
                        "viewer-previous",
                        "icons/chevron-left.svg",
                        "mediaGallery.previous",
                    )
                    .disabled(place.is_none_or(|(ix, _)| ix == 0))
                    .on_click(cx.listener(|this, _, _, cx| this.go(-1, cx))),
                )
            })
            .child(
                button(
                    "viewer-zoom-out",
                    "icons/zoom-out.svg",
                    "mediaGallery.zoomOut",
                )
                .disabled(!can_zoom || scale <= ZOOM_MIN)
                .on_click(cx.listener(|this, _, _, cx| this.zoom_step(-1., cx))),
            )
            .child(
                div()
                    .min_w(px(44.))
                    .text_center()
                    .text_sm()
                    .child(format!("{}%", (scale * 100.).round())),
            )
            .child(
                button("viewer-zoom-in", "icons/zoom-in.svg", "mediaGallery.zoomIn")
                    .disabled(!can_zoom || scale >= ZOOM_MAX)
                    .on_click(cx.listener(|this, _, _, cx| this.zoom_step(1., cx))),
            )
            .child(
                button(
                    "viewer-fit",
                    "icons/move-horizontal.svg",
                    "shortcut.resetZoom",
                )
                .disabled(self.zoom == Zoom::FIT)
                .on_click(cx.listener(|this, _, _, cx| this.fit(cx))),
            )
            .when(place.is_some_and(|(_, count)| count > 1), |this| {
                this.child(
                    button(
                        "viewer-next",
                        "icons/chevron-right.svg",
                        "mediaGallery.next",
                    )
                    .disabled(!place.is_some_and(|(ix, count)| ix + 1 < count))
                    .on_click(cx.listener(|this, _, _, cx| this.go(1, cx))),
                )
            });

        let (media, room_id, event_id) = (
            self.media.clone(),
            self.room_id.clone(),
            self.current.clone(),
        );
        let save_is_image = match listed {
            Some(item) => matches!(
                item.media.kind,
                TimelineMediaKind::Image | TimelineMediaKind::Sticker
            ),
            None => !is_video,
        };
        let save_timestamp_ms = listed.map(|item| item.timestamp_ms).or_else(|| {
            self.timeline.as_ref().and_then(|timeline| {
                timeline
                    .read(cx)
                    .items()
                    .iter()
                    .find(|item| {
                        matches!(&item.id, TimelineItemId::Event { event_id } if event_id == &self.current)
                    })
                    .and_then(|item| item.timestamp_ms)
            })
        });
        let save = self.media.read(cx).save_state(&self.current);
        let save_too_large = loaded_too_large || save == Some(SaveState::TooLarge);
        let name = filename;
        let save_button = Button::new("viewer-save")
            .small()
            .outline()
            .label(match save {
                _ if save_too_large => t("timeline.mediaDownloadTooLarge"),
                Some(SaveState::Saving) => t("timeline.mediaDownloadPending"),
                Some(SaveState::Saved) => t("settings.propertySaved"),
                _ => t("settings.propertySave"),
            })
            .disabled(save_too_large || save == Some(SaveState::Saving))
            .on_click(move |_, _, cx| {
                media.update(cx, |m, cx| {
                    m.save_with_meta(
                        &room_id,
                        &event_id,
                        &name,
                        save_is_image,
                        save_timestamp_ms,
                        cx,
                    )
                })
            });

        let action_menu = self.timeline.as_ref().and_then(|timeline| {
            let timeline_ref = timeline.read(cx);
            let item = timeline_ref.items().iter().find(|item| {
                matches!(&item.id, TimelineItemId::Event { event_id } if event_id == &self.current)
            })?;
            let can_write = state.conversation_access().send_admitted;
            let can_forward = can_write && item.actions.can_forward;
            let can_view_source = item.actions.can_view_source;
            let can_redact = can_write && !item.is_redacted && item.can_redact;
            if !can_forward && !can_view_source && !can_redact {
                return None;
            }
            let env = crate::row::Env {
                view: timeline.clone(),
                store: self.store.clone(),
                media: self.media.clone(),
                key: timeline_ref.key().clone(),
                overlays: std::rc::Rc::default(),
            };
            let event_id = self.current.clone();
            Some(
                Popover::new("viewer-actions-menu")
                    .anchor(Anchor::BottomRight)
                    .trigger(
                        Button::new("viewer-actions")
                            .debug_selector(|| "viewer-actions".to_owned())
                            .ghost()
                            .small()
                            .icon(Icon::empty().path("icons/ellipsis.svg"))
                            .accessibility_label(t("timeline.messageActions"))
                            .tooltip(t("timeline.messageActions")),
                    )
                    .content(
                        move |_: &mut PopoverState,
                              _: &mut Window,
                              cx: &mut Context<PopoverState>| {
                            let popover = cx.entity();
                            let mut items = v_flex()
                                .id("viewer-actions-popover")
                                .debug_selector(|| "viewer-actions-popover".to_owned())
                                .min_w(px(180.))
                                .gap_1();
                            if can_forward {
                                let (env, event_id, popover) =
                                    (env.clone(), event_id.clone(), popover.clone());
                                let label = t("timeline.forwardMessage");
                                items = items.child(
                                    Button::new("viewer-action-forward")
                                        .ghost()
                                        .small()
                                        .w_full()
                                        .justify_start()
                                        .icon(Icon::empty().path("icons/forward.svg"))
                                        .child(div().child(label.clone()).test_text(label))
                                        .on_click(move |_, window, cx| {
                                            let (env, event_id) = (env.clone(), event_id.clone());
                                            popover.update(cx, |s, cx| s.dismiss(window, cx));
                                            crate::ui::close_dialog(window, cx);
                                            window.defer(cx, move |window, cx| {
                                                crate::row::actions::open_forward(
                                                    &env, &event_id, window, cx,
                                                );
                                            });
                                        }),
                                );
                            }
                            if can_view_source {
                                let (env, event_id, popover) =
                                    (env.clone(), event_id.clone(), popover.clone());
                                let label = t("timeline.viewSource");
                                items = items.child(
                                    Button::new("viewer-action-source")
                                        .ghost()
                                        .small()
                                        .w_full()
                                        .justify_start()
                                        .icon(Icon::empty().path("icons/code.svg"))
                                        .child(div().child(label.clone()).test_text(label))
                                        .on_click(move |_, window, cx| {
                                            let (env, event_id) = (env.clone(), event_id.clone());
                                            popover.update(cx, |s, cx| s.dismiss(window, cx));
                                            crate::ui::close_dialog(window, cx);
                                            window.defer(cx, move |window, cx| {
                                                crate::row::actions::open_source(
                                                    &env, &event_id, window, cx,
                                                );
                                            });
                                        }),
                                );
                            }
                            if can_redact {
                                let (env, event_id, popover) =
                                    (env.clone(), event_id.clone(), popover.clone());
                                let label = t("timeline.removeMessage");
                                items = items.child(
                                    Button::new("viewer-action-remove")
                                        .debug_selector(|| "viewer-action-remove".to_owned())
                                        .danger()
                                        .ghost()
                                        .small()
                                        .w_full()
                                        .justify_start()
                                        .icon(IconName::Delete)
                                        .child(div().child(label.clone()).test_text(label))
                                        .on_click(move |_, window, cx| {
                                            let (env, event_id) = (env.clone(), event_id.clone());
                                            popover.update(cx, |s, cx| s.dismiss(window, cx));
                                            crate::ui::close_dialog(window, cx);
                                            window.defer(cx, move |window, cx| {
                                                crate::row::toolbar::confirm_delete(
                                                    &env, &event_id, window, cx,
                                                );
                                            });
                                        }),
                                );
                            }
                            items
                        },
                    ),
            )
        });

        // Loading older media, failing to, and the end of them.
        let status = match (place.is_some(), pagination) {
            (true, MediaGalleryPagination::Loading) if at_oldest => Some(
                h_flex()
                    .gap_2()
                    .child(Spinner::new().small())
                    .child(t("mediaGallery.loadingOlder"))
                    .into_any_element(),
            ),
            (true, MediaGalleryPagination::Failed) if at_oldest => Some(
                h_flex()
                    .gap_2()
                    .child(t("mediaGallery.loadOlderFailed"))
                    .child(
                        Button::new("viewer-older-retry")
                            .outline()
                            .small()
                            .label(t("mediaGallery.retry"))
                            .on_click(cx.listener(|this, _, _, cx| this.retry_older(cx))),
                    )
                    .into_any_element(),
            ),
            (true, MediaGalleryPagination::ReachedStart) if at_oldest && !more => Some(
                div()
                    .child(t("timeline.conversationStart"))
                    .into_any_element(),
            ),
            _ => None,
        };

        v_flex()
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::key))
            .gap_2()
            .items_center()
            .w(px(stage.0))
            .max_w_full()
            .child(header.w_full())
            .child(stage_view)
            .child(toolbar)
            .child(
                h_flex()
                    .gap_3()
                    .items_center()
                    .min_h(px(28.))
                    .text_sm()
                    .text_color(muted)
                    .children(status)
                    .child(save_button)
                    .children(action_menu),
            )
    }
}

pub fn open(
    store: Entity<Store>,
    media: Entity<MediaCache>,
    room_id: String,
    picture: Picture,
    window: &mut Window,
    cx: &mut App,
) {
    open_with(store, media, room_id, picture, false, None, window, cx);
}

/// Opens the viewer from a timeline row, enabling per-message footer actions.
pub fn open_in_timeline(
    store: Entity<Store>,
    media: Entity<MediaCache>,
    room_id: String,
    picture: Picture,
    timeline: Entity<TimelineView>,
    window: &mut Window,
    cx: &mut App,
) {
    open_with(
        store,
        media,
        room_id,
        picture,
        false,
        Some(timeline),
        window,
        cx,
    );
}

/// Opens the viewer on a video, which plays as soon as it is there: the reader
/// pressed play.
pub fn open_video(
    store: Entity<Store>,
    media: Entity<MediaCache>,
    room_id: String,
    picture: Picture,
    window: &mut Window,
    cx: &mut App,
) {
    open_with(store, media, room_id, picture, true, None, window, cx);
}

/// Opens the viewer on a video from a timeline row, enabling per-message footer actions.
pub fn open_video_in_timeline(
    store: Entity<Store>,
    media: Entity<MediaCache>,
    room_id: String,
    picture: Picture,
    timeline: Entity<TimelineView>,
    window: &mut Window,
    cx: &mut App,
) {
    open_with(
        store,
        media,
        room_id,
        picture,
        true,
        Some(timeline),
        window,
        cx,
    );
}

#[allow(clippy::too_many_arguments)]
fn open_with(
    store: Entity<Store>,
    media: Entity<MediaCache>,
    room_id: String,
    picture: Picture,
    video: bool,
    timeline: Option<Entity<TimelineView>>,
    window: &mut Window,
    cx: &mut App,
) {
    let account = koushi_gpui_bridge::account_key(store.read(cx).state());
    let viewer = cx.new(|cx| {
        let mut viewer = Viewer::new(store, media, room_id, account, picture, cx);
        if let Some(timeline) = timeline {
            viewer = viewer.with_timeline(timeline);
        }
        if video {
            viewer.play_when_ready();
        }
        viewer
    });
    let focus = viewer.focus_handle(cx);
    let width = (window.viewport_size().width.as_f32() * 0.85).min(1480.);
    window.open_dialog(cx, move |dialog, _, _| {
        dialog
            .w(px(width))
            .centered()
            .overlay_closable(true)
            .keyboard(true)
            .child(viewer.clone())
    });
    window.focus(&focus, cx);
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::prelude::v1::test;

    const STAGE: (f32, f32) = (800., 600.);
    const PICTURE: (f32, f32) = (800., 400.);

    #[test]
    fn pages_without_pictures_are_not_read_on_forever() {
        use MediaGalleryPagination::{Idle, Loading};
        let mut paging = Paging::default();
        let asks = |paging: &mut Paging| {
            (0..50)
                .filter(|_| {
                    let ask = paging.wanted(true, Idle, 1);
                    paging.wanted(true, Loading, 1);
                    ask
                })
                .count()
        };
        assert_eq!(asks(&mut paging), usize::from(MAX_BARREN));
        paging.moved();
        assert_eq!(asks(&mut paging), usize::from(MAX_BARREN));
        // A page with a picture lets it go on.
        assert!(paging.wanted(true, Idle, 2));
    }

    #[test]
    fn zoom_stays_between_its_limits() {
        let mut zoom = Zoom::FIT;
        for _ in 0..40 {
            zoom.step(1., PICTURE, STAGE);
        }
        assert_eq!(zoom.scale(), ZOOM_MAX);
        for _ in 0..40 {
            zoom.step(-1., PICTURE, STAGE);
        }
        assert_eq!(zoom.scale(), ZOOM_MIN);
        zoom.by_factor(1000., PICTURE, STAGE);
        assert_eq!(zoom.scale(), ZOOM_MAX);
        zoom.by_factor(f32::NAN, PICTURE, STAGE);
        zoom.by_factor(-1., PICTURE, STAGE);
        assert_eq!(zoom.scale(), ZOOM_MAX);
    }

    #[test]
    fn the_picture_never_leaves_the_stage() {
        let mut zoom = Zoom::FIT;
        // A fitted picture does not move.
        assert!(!zoom.pan_by(500., 500., PICTURE, STAGE));
        assert_eq!(zoom.pan(), (0., 0.));
        zoom.step(4., PICTURE, STAGE);
        assert_eq!(zoom.scale(), 2.);
        // Twice 800 by 400 against 800 by 600: 400 sideways, 100 up and down.
        assert!(zoom.pan_by(10_000., -10_000., PICTURE, STAGE));
        assert_eq!(zoom.pan(), (400., -100.));
        // Zooming out takes in the limits it had.
        zoom.step(-2., PICTURE, STAGE);
        assert_eq!(zoom.pan(), (200., 0.));
        zoom.step(-2., PICTURE, STAGE);
        assert_eq!(zoom.pan(), (0., 0.));
        // A smaller stage holds a panned picture too.
        zoom.step(4., PICTURE, STAGE);
        zoom.pan_to((400., 100.), PICTURE, STAGE);
        zoom.clamp(PICTURE, (1000., 700.));
        assert_eq!(zoom.pan(), (300., 50.));
    }
}
