//! Audio and video played inside the window.
//!
//! `Player` is the view that owns one engine and draws its controls (and, for
//! video, its frames); it is the only owner, so dropping it stops the sound and
//! gives the system's player back. `Players` is the book of those a timeline
//! row owns, so that at most one row sounds at a time and a row that leaves the
//! screen takes its player with it. The engine is a trait: the system's player
//! lives in `macos`, tests use a fake, and other systems have none (a file is
//! then opened in another application, as before).

use std::{
    any::Any,
    collections::{HashMap, HashSet},
    path::Path,
    sync::Arc,
    time::Duration,
};

use crate::i18n::t;
use futures::{StreamExt as _, channel::mpsc};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    component::{
        ActiveTheme as _, Icon, Sizable as _,
        button::{Button, ButtonVariants as _},
        h_flex,
        slider::{Slider, SliderEvent, SliderState},
        v_flex,
    },
    *,
};

#[cfg(target_os = "macos")]
mod macos;

/// The largest file played in the window, as in the shipped client; a larger
/// one is only saved.
pub const MAX_BYTES: u64 = 64 * 1024 * 1024;
/// Resolution of the position slider.
const SLIDER_STEPS: f32 = 1000.;
/// One arrow key press moves the position this far.
pub const SEEK_STEP: Duration = Duration::from_secs(5);
/// This close to the end is the end.
const AT_END: Duration = Duration::from_millis(50);
/// How often the clock of an audio player is redrawn while it plays.
const TICK: Duration = Duration::from_millis(250);
/// Frames asked for after a load or a seek, while paused, to find the one that
/// belongs to the new position.
const FRAMES_AFTER_SEEK: u32 = 240;

/// Whether this system plays media in the window at all.
pub const fn supported() -> bool {
    cfg!(target_os = "macos")
}

/// Whether a file of this size may be played in the window.
pub fn fits(size: Option<u64>) -> bool {
    size.is_none_or(|size| size <= MAX_BYTES)
}

/// The MIME type of a media file, from its first bytes. The files Core keeps
/// have no extension, and what the sender says about one is not trusted. What
/// is not named here is not handed to the system, playlists above all: they
/// point elsewhere.
pub fn container(head: &[u8]) -> Option<&'static str> {
    let at = |from: usize, tag: &[u8]| head.get(from..from + tag.len()) == Some(tag);
    if at(4, b"ftyp") {
        return Some(if at(8, b"qt  ") {
            "video/quicktime"
        } else if at(8, b"M4A ") {
            "audio/mp4"
        } else {
            "video/mp4"
        });
    }
    if [b"moov", b"mdat", b"wide", b"free"]
        .iter()
        .any(|tag| at(4, *tag))
    {
        return Some("video/quicktime");
    }
    if at(0, b"RIFF") && at(8, b"WAVE") {
        return Some("audio/wav");
    }
    if at(0, b"FORM") && (at(8, b"AIFF") || at(8, b"AIFC")) {
        return Some("audio/aiff");
    }
    if at(0, b"ID3") {
        return Some("audio/mpeg");
    }
    if at(0, b"fLaC") {
        return Some("audio/flac");
    }
    if at(0, b"caff") {
        return Some("audio/x-caf");
    }
    if at(0, b"OggS") {
        return Some("audio/ogg");
    }
    match head {
        // An MPEG audio frame; layer 0 is AAC in ADTS.
        [0xff, second, ..] if second & 0xe0 == 0xe0 => Some(if second & 0x06 == 0 {
            "audio/aac"
        } else {
            "audio/mpeg"
        }),
        _ => None,
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Kind {
    Audio,
    Video,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Status {
    Loading,
    Ready,
    /// The system cannot decode the file.
    Unsupported,
    /// The file is larger than its sender said, and than what is played here.
    TooLarge,
    /// Anything else that went wrong.
    Failed,
}

/// What an engine reports when it is asked.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Poll {
    pub status: Status,
    pub position: Duration,
    pub duration: Option<Duration>,
    /// Playback reached the end and stopped there.
    pub ended: bool,
}

impl Poll {
    pub const LOADING: Self = Self {
        status: Status::Loading,
        position: Duration::ZERO,
        duration: None,
        ended: false,
    };
}

/// One video frame, in the form the window draws.
pub struct Frame {
    #[cfg(target_os = "macos")]
    pub(crate) source: SurfaceSource,
}

/// What a player does underneath. It lives and dies on the main thread, and
/// letting go of it must stop all sound.
pub trait Engine {
    fn play(&mut self);
    fn pause(&mut self);
    fn seek(&mut self, to: Duration);
    fn set_volume(&mut self, volume: f32);
    fn set_muted(&mut self, muted: bool);
    fn poll(&mut self) -> Poll;
    /// The frame to show now, if there is a newer one than the last returned.
    fn frame(&mut self) -> Option<Frame>;
}

/// Called from any thread when the engine has news.
pub type Wake = Arc<dyn Fn() + Send + Sync>;

/// An engine over the local file at `path`, or `None` where this system has no
/// player. Only a local file is ever opened.
pub fn open(path: &Path, kind: Kind, wake: Wake) -> Option<Box<dyn Engine>> {
    // A test may stand in its own engine, since the system's needs the main thread.
    #[cfg(feature = "local-qa")]
    if let Some(engine) = FACTORY.with(|factory| {
        factory
            .borrow()
            .as_ref()
            .map(|make| make(path, kind, wake.clone()))
    }) {
        return engine;
    }
    #[cfg(target_os = "macos")]
    {
        macos::Native::open(path, kind, wake).map(|native| Box::new(native) as Box<dyn Engine>)
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = (path, kind, wake);
        None
    }
}

#[cfg(feature = "local-qa")]
type Factory = Box<dyn Fn(&Path, Kind, Wake) -> Option<Box<dyn Engine>>>;

#[cfg(feature = "local-qa")]
thread_local! {
    static FACTORY: std::cell::RefCell<Option<Factory>> = const { std::cell::RefCell::new(None) };
}

/// Makes this thread's players over `make`'s engines instead of the system's;
/// for tests.
#[cfg(feature = "local-qa")]
pub fn use_engines(make: impl Fn(&Path, Kind, Wake) -> Option<Box<dyn Engine>> + 'static) {
    FACTORY.with(|factory| *factory.borrow_mut() = Some(Box::new(make)));
}

/// What a player tells its host.
pub enum PlayerEvent {
    /// Escape was pressed on the player itself.
    Dismiss,
}

impl EventEmitter<PlayerEvent> for Player {}

/// Every player there is, whoever owns it.
#[derive(Default)]
struct Alive(Vec<WeakEntity<Player>>);

impl Global for Alive {}

/// Silences every player, for a window that is put away with its controls.
pub fn pause_all(cx: &mut App) {
    for player in cx.default_global::<Alive>().0.clone() {
        let _ = player.update(cx, |player, cx| player.pause(cx));
    }
}

pub struct Player {
    kind: Kind,
    label: SharedString,
    engine: Box<dyn Engine>,
    poll: Poll,
    playing: bool,
    /// Play as soon as the engine is ready.
    play_when_ready: bool,
    volume: f32,
    muted: bool,
    frame: Option<Frame>,
    frames_wanted: u32,
    position: Entity<SliderState>,
    volume_slider: Entity<SliderState>,
    scrubbing: bool,
    focus: FocusHandle,
    /// Redraws the clock of an audio player while it plays; nothing runs when
    /// it is paused.
    ticker: Option<Task<()>>,
    /// Keeps the file on disk while the player holds it.
    _hold: Option<Arc<dyn Any>>,
    _wake: Task<()>,
    _subscriptions: Vec<Subscription>,
}

impl Player {
    /// A player over the file at `path`, as an entity; `None` where this
    /// system has no engine. `label` names the media for assistive technology;
    /// `hold` is what keeps the file on disk, released with the player.
    pub fn create(
        path: &Path,
        kind: Kind,
        label: SharedString,
        hold: Option<Arc<dyn Any>>,
        cx: &mut App,
    ) -> Option<Entity<Self>> {
        let (tx, rx) = mpsc::unbounded::<()>();
        let wake: Wake = Arc::new(move || {
            let _ = tx.unbounded_send(());
        });
        let engine = open(path, kind, wake)?;
        let player = cx.new(|cx| {
            let mut this = Self::with_engine(engine, kind, label, rx, cx);
            this._hold = hold;
            this
        });
        let alive = &mut cx.default_global::<Alive>().0;
        alive.retain(|player| player.upgrade().is_some());
        alive.push(player.downgrade());
        Some(player)
    }

    /// A player over any engine; `news` is what the engine's wake sends into.
    pub fn with_engine(
        engine: Box<dyn Engine>,
        kind: Kind,
        label: SharedString,
        mut news: mpsc::UnboundedReceiver<()>,
        cx: &mut Context<Self>,
    ) -> Self {
        let position = cx.new(|_| SliderState::new().min(0.).max(SLIDER_STEPS).step(1.));
        let volume_slider = cx.new(|_| {
            SliderState::new()
                .min(0.)
                .max(100.)
                .step(1.)
                .default_value(100.)
        });
        let subscriptions = vec![
            cx.subscribe(&position, |this, _, event: &SliderEvent, cx| match event {
                SliderEvent::Change(_) => this.scrubbing = true,
                SliderEvent::Release(value) => {
                    this.scrubbing = false;
                    this.seek_fraction(value.end() / SLIDER_STEPS, cx);
                }
            }),
            cx.subscribe(&volume_slider, |this, _, event: &SliderEvent, cx| {
                if let SliderEvent::Change(value) = event {
                    // Moving the volume of a muted player lets it sound.
                    if this.muted && value.end() > 0. {
                        this.set_muted(false, cx);
                    }
                    this.set_volume(value.end() / 100., cx);
                }
            }),
        ];
        let wake = cx.spawn(async move |this, cx| {
            while news.next().await.is_some() {
                if this.update(cx, |this, cx| this.refresh(cx)).is_err() {
                    break;
                }
            }
        });
        let mut this = Self {
            kind,
            label,
            engine,
            poll: Poll::LOADING,
            playing: false,
            play_when_ready: false,
            volume: 1.,
            muted: false,
            frame: None,
            frames_wanted: 0,
            position,
            volume_slider,
            scrubbing: false,
            focus: cx.focus_handle(),
            ticker: None,
            _hold: None,
            _wake: wake,
            _subscriptions: subscriptions,
        };
        this.poll = this.engine.poll();
        this
    }

    pub fn kind(&self) -> Kind {
        self.kind
    }

    pub fn status(&self) -> Status {
        self.poll.status
    }

    pub fn is_playing(&self) -> bool {
        self.playing
    }

    pub fn position(&self) -> Duration {
        self.poll.position
    }

    pub fn duration(&self) -> Option<Duration> {
        self.poll.duration
    }

    pub fn volume(&self) -> f32 {
        self.volume
    }

    pub fn is_muted(&self) -> bool {
        self.muted
    }

    /// Whether a frame has been drawn from the video so far.
    pub fn has_frame(&self) -> bool {
        self.frame.is_some()
    }

    /// Whether the player still asks for redraws (a video that plays, or looks
    /// for the frame of a new position).
    pub fn is_drawing(&self) -> bool {
        self.kind == Kind::Video && (self.playing || self.frames_wanted > 0)
    }

    pub fn focus_handle(&self) -> FocusHandle {
        self.focus.clone()
    }

    /// Reads the engine again; called when it has news and while it plays.
    pub fn refresh(&mut self, cx: &mut Context<Self>) {
        let was = self.poll.status;
        self.poll = self.engine.poll();
        if was != Status::Ready && self.poll.status == Status::Ready {
            self.frames_wanted = FRAMES_AFTER_SEEK;
            if self.play_when_ready {
                self.play_when_ready = false;
                self.play(cx);
            }
        }
        if matches!(
            self.poll.status,
            Status::Unsupported | Status::TooLarge | Status::Failed
        ) {
            self.stop_clock();
            self.playing = false;
        }
        if self.playing && self.poll.ended {
            self.playing = false;
            self.stop_clock();
        }
        cx.notify();
    }

    /// Starts playing, now or when the file is ready.
    pub fn play(&mut self, cx: &mut Context<Self>) {
        match self.poll.status {
            Status::Loading => self.play_when_ready = true,
            Status::Ready => {
                // At the end, however it was reached, it starts over.
                if self.poll.ended
                    || self
                        .poll
                        .duration
                        .is_some_and(|total| self.poll.position + AT_END >= total)
                {
                    self.engine.seek(Duration::ZERO);
                }
                self.engine.play();
                self.playing = true;
                self.poll = self.engine.poll();
                self.poll.ended = false;
                self.start_clock(cx);
            }
            Status::Unsupported | Status::TooLarge | Status::Failed => {}
        }
        cx.notify();
    }

    pub fn pause(&mut self, cx: &mut Context<Self>) {
        self.play_when_ready = false;
        if self.playing {
            self.engine.pause();
            self.playing = false;
            self.stop_clock();
            self.poll = self.engine.poll();
        }
        cx.notify();
    }

    pub fn toggle(&mut self, cx: &mut Context<Self>) {
        if self.playing || self.play_when_ready {
            self.pause(cx);
        } else {
            self.play(cx);
        }
    }

    pub fn seek(&mut self, to: Duration, cx: &mut Context<Self>) {
        if self.poll.status != Status::Ready {
            return;
        }
        let to = self.poll.duration.map_or(to, |total| to.min(total));
        self.engine.seek(to);
        self.poll.position = to;
        self.poll.ended = false;
        self.frames_wanted = FRAMES_AFTER_SEEK;
        cx.notify();
    }

    fn seek_fraction(&mut self, fraction: f32, cx: &mut Context<Self>) {
        if let Some(total) = self.poll.duration {
            self.seek(total.mul_f32(fraction.clamp(0., 1.)), cx);
        }
    }

    /// An arrow key: `forwards` or back by the step.
    pub fn seek_by(&mut self, forwards: bool, cx: &mut Context<Self>) {
        let now = self.poll.position;
        let to = if forwards {
            now + SEEK_STEP
        } else {
            now.saturating_sub(SEEK_STEP)
        };
        self.seek(to, cx);
    }

    pub fn set_muted(&mut self, muted: bool, cx: &mut Context<Self>) {
        self.muted = muted;
        self.engine.set_muted(muted);
        cx.notify();
    }

    pub fn set_volume(&mut self, volume: f32, cx: &mut Context<Self>) {
        self.volume = volume.clamp(0., 1.);
        self.engine.set_volume(self.volume);
        cx.notify();
    }

    /// Handles a key the way the controls do; whether it was used.
    pub fn key(&mut self, key: &str, cx: &mut Context<Self>) -> bool {
        match key {
            "space" => self.toggle(cx),
            "left" => self.seek_by(false, cx),
            "right" => self.seek_by(true, cx),
            "m" => {
                let muted = !self.muted;
                self.set_muted(muted, cx);
            }
            _ => return false,
        }
        true
    }

    /// An audio player redraws its clock a few times a second while it plays;
    /// a video redraws with its frames.
    fn start_clock(&mut self, cx: &mut Context<Self>) {
        if self.kind != Kind::Audio || self.ticker.is_some() {
            return;
        }
        self.ticker = Some(cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(TICK).await;
                if this.update(cx, |this, cx| this.refresh(cx)).is_err() {
                    break;
                }
            }
        }));
    }

    fn stop_clock(&mut self) {
        self.ticker = None;
    }
}

impl Drop for Player {
    fn drop(&mut self) {
        // The engine's own drop releases the system's player; stopping first
        // makes the silence immediate whatever it holds on to.
        self.engine.pause();
    }
}

impl Focusable for Player {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

/// "3:05" or "1:02:03".
pub fn clock(time: Duration) -> String {
    let seconds = time.as_secs();
    let (hours, minutes, seconds) = (seconds / 3600, seconds / 60 % 60, seconds % 60);
    if hours > 0 {
        format!("{hours}:{minutes:02}:{seconds:02}")
    } else {
        format!("{minutes}:{seconds:02}")
    }
}

impl Render for Player {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // A video draws its newest frame while it plays, and for a short while
        // after a seek or the load; a paused player asks for nothing.
        if self.kind == Kind::Video && (self.playing || self.frames_wanted > 0) {
            {
                let to = self.poll.position;
                self.poll = self.engine.poll();
                if !self.playing && self.poll.status == Status::Ready {
                    // The clock keeps the time asked for while it is sought.
                    self.poll.position = to;
                }
                if self.poll.ended {
                    self.playing = false;
                }
                if matches!(
                    self.poll.status,
                    Status::Unsupported | Status::TooLarge | Status::Failed
                ) {
                    self.playing = false;
                }
            }
            if let Some(frame) = self.engine.frame() {
                self.frame = Some(frame);
                if !self.playing {
                    self.frames_wanted = self.frames_wanted.min(3);
                }
            }
            if !self.playing {
                self.frames_wanted = self.frames_wanted.saturating_sub(1);
            }
            if self.playing || self.frames_wanted > 0 {
                window.request_animation_frame();
            }
        }

        let duration = self.poll.duration;
        if !self.scrubbing {
            let fraction = duration
                .filter(|total| !total.is_zero())
                .map_or(0., |total| {
                    (self.poll.position.as_secs_f32() / total.as_secs_f32()).clamp(0., 1.)
                });
            let want = fraction * SLIDER_STEPS;
            let slider = self.position.clone();
            if (slider.read(cx).value().end() - want).abs() > 0.5 {
                slider.update(cx, |slider, cx| slider.set_value(want, window, cx));
            }
        }
        let want_volume = if self.muted { 0. } else { self.volume * 100. };
        let slider = self.volume_slider.clone();
        if (slider.read(cx).value().end() - want_volume).abs() > 0.5 {
            slider.update(cx, |slider, cx| slider.set_value(want_volume, window, cx));
        }

        let theme = cx.theme().clone();
        let ready = self.poll.status == Status::Ready;
        let playing = self.playing;
        let muted = self.muted || self.volume <= 0.;
        let time = format!(
            "{} / {}",
            clock(self.poll.position),
            duration.map_or_else(|| "-:--".to_owned(), clock)
        );

        let controls = h_flex()
            .gap_2()
            .items_center()
            .w_full()
            .px_2()
            .py_1()
            .child(
                Button::new("player-toggle")
                    .ghost()
                    .small()
                    .icon(Icon::empty().path(if playing {
                        "icons/pause.svg"
                    } else {
                        "icons/play.svg"
                    }))
                    .accessibility_label(t(if playing {
                        "timeline.mediaPlayerPause"
                    } else {
                        "timeline.mediaPlayerPlay"
                    }))
                    .on_click(cx.listener(|this, _, _, cx| this.toggle(cx))),
            )
            .child(
                div()
                    .flex_none()
                    .min_w(px(84.))
                    .text_xs()
                    .text_color(theme.muted_foreground)
                    .debug_selector(|| "player-time".to_owned())
                    .child(time),
            )
            .child(
                div().flex_1().min_w_0().child(
                    Slider::new(&self.position)
                        .horizontal()
                        .disabled(!ready)
                        .accessibility_label(t("timeline.mediaPlayerSeek")),
                ),
            )
            .child(
                Button::new("player-mute")
                    .ghost()
                    .small()
                    .icon(Icon::empty().path(if muted {
                        "icons/volume-x.svg"
                    } else {
                        "icons/volume-2.svg"
                    }))
                    .accessibility_label(t(if muted {
                        "timeline.mediaPlayerUnmute"
                    } else {
                        "timeline.mediaPlayerMute"
                    }))
                    .on_click(cx.listener(|this, _, _, cx| {
                        let muted = !this.muted;
                        this.set_muted(muted, cx);
                    })),
            )
            .child(
                div().flex_none().w(px(72.)).child(
                    Slider::new(&self.volume_slider)
                        .horizontal()
                        .accessibility_label(t("timeline.mediaPlayerVolume")),
                ),
            );

        // A file the system cannot play says so, where the controls would be.
        let problem = match self.poll.status {
            Status::Unsupported => Some(t("timeline.mediaPlayerUnsupportedFormat")),
            Status::TooLarge => Some(t("timeline.mediaPlayerTooLarge")),
            Status::Failed => Some(t("timeline.mediaDownloadFailed")),
            Status::Loading | Status::Ready => None,
        };
        let video = self.kind == Kind::Video;
        v_flex()
            .id("player")
            .role(Role::Group)
            .aria_label(self.label.clone())
            .track_focus(&self.focus)
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, window, cx| window.focus(&this.focus, cx)),
            )
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                let modifiers = event.keystroke.modifiers;
                // Shift with an arrow pages the viewer.
                if modifiers.modified() {
                    return;
                }
                if event.keystroke.key == "escape" {
                    cx.emit(PlayerEvent::Dismiss);
                    // A dialog that holds a video closes by itself.
                    if this.kind == Kind::Audio {
                        cx.stop_propagation();
                    }
                } else if event.keystroke.key == "space" && !this.focus.is_focused(window) {
                    // It presses the button that has the focus.
                } else if this.key(event.keystroke.key.as_str(), cx) {
                    cx.stop_propagation();
                }
            }))
            .size_full()
            .when(video && problem.is_none(), |this| {
                this.child(
                    div()
                        .flex_1()
                        .min_h_0()
                        .w_full()
                        .bg(gpui_kit::black())
                        .debug_selector(|| "player-video".to_owned())
                        .children(self.video_element()),
                )
            })
            .map(|this| match problem {
                Some(text) => this.child(
                    div()
                        .flex_1()
                        .flex()
                        .items_center()
                        .justify_center()
                        .px_2()
                        .py_1()
                        .text_xs()
                        .text_color(theme.muted_foreground)
                        .debug_selector(|| "player-problem".to_owned())
                        .child(text),
                ),
                None => this.child(controls),
            })
    }
}

impl Player {
    #[cfg(target_os = "macos")]
    fn video_element(&self) -> Option<impl IntoElement> {
        self.frame.as_ref().map(|frame| {
            surface(frame.source.clone())
                .size_full()
                .object_fit(ObjectFit::Contain)
        })
    }

    #[cfg(not(target_os = "macos"))]
    fn video_element(&self) -> Option<Div> {
        None
    }
}

/// One timeline row's slot in the book of players.
enum Slot {
    /// The reader asked to play; the file is on its way.
    Wanted,
    /// Dropping the slot drops the player and ends its subscription.
    Playing(Entity<Player>, #[allow(dead_code)] Subscription),
}

/// The players that timeline rows own, by the view that shows the row and the
/// event. Only one is ever playing, and a row that leaves the screen, a view
/// that closes or a message that is redacted takes its slot with it.
#[derive(Default)]
pub struct Players {
    slots: HashMap<(EntityId, String), Slot>,
}

/// What a row shows in place of its player.
pub enum RowState {
    Idle,
    Wanted,
    Playing(Entity<Player>),
}

impl Players {
    pub fn state(&self, owner: EntityId, event_id: &str) -> RowState {
        match self.slots.get(&(owner, event_id.to_owned())) {
            None => RowState::Idle,
            Some(Slot::Wanted) => RowState::Wanted,
            Some(Slot::Playing(player, _)) => RowState::Playing(player.clone()),
        }
    }

    /// The reader pressed play: other players stop now, this one starts when
    /// its file is there.
    pub fn want(&mut self, owner: EntityId, event_id: &str) {
        self.release_all();
        self.slots
            .insert((owner, event_id.to_owned()), Slot::Wanted);
    }

    /// Puts a player in the slot; any other player is released first.
    pub fn start(
        &mut self,
        owner: EntityId,
        event_id: &str,
        player: Entity<Player>,
        subscription: Subscription,
    ) {
        self.release_all();
        self.slots.insert(
            (owner, event_id.to_owned()),
            Slot::Playing(player, subscription),
        );
    }

    pub fn release(&mut self, owner: EntityId, event_id: &str) -> bool {
        self.slots.remove(&(owner, event_id.to_owned())).is_some()
    }

    /// Releases every player and every wish to play.
    pub fn release_all(&mut self) -> bool {
        let any = !self.slots.is_empty();
        self.slots.clear();
        any
    }

    /// A view closed.
    pub fn release_owner(&mut self, owner: EntityId) -> bool {
        let before = self.slots.len();
        self.slots.retain(|(o, _), _| *o != owner);
        self.slots.len() != before
    }

    /// Keeps only the slots of `owner` whose message is among `visible`;
    /// whether any went.
    pub fn retain(&mut self, owner: EntityId, visible: &HashSet<String>) -> bool {
        let before = self.slots.len();
        self.slots
            .retain(|(o, event_id), _| *o != owner || visible.contains(event_id));
        self.slots.len() != before
    }

    /// Whether the focus is in one of the players.
    pub fn focused(&self, window: &Window, cx: &App) -> bool {
        self.slots.values().any(|slot| match slot {
            Slot::Playing(player, _) => player.read(cx).focus.contains_focused(window, cx),
            Slot::Wanted => false,
        })
    }

    pub fn is_empty(&self) -> bool {
        self.slots.is_empty()
    }

    /// How many players are alive.
    pub fn playing(&self) -> usize {
        self.slots
            .values()
            .filter(|slot| matches!(slot, Slot::Playing(..)))
            .count()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::prelude::v1::test;

    #[test]
    fn the_clock_reads_like_a_player() {
        assert_eq!(clock(Duration::from_secs(0)), "0:00");
        assert_eq!(clock(Duration::from_secs(65)), "1:05");
        assert_eq!(clock(Duration::from_secs(3723)), "1:02:03");
    }

    #[test]
    fn files_are_told_by_their_first_bytes() {
        assert_eq!(container(b"\0\0\0\x20ftypisom"), Some("video/mp4"));
        assert_eq!(container(b"\0\0\0\x20ftypM4A "), Some("audio/mp4"));
        assert_eq!(container(b"\0\0\0\x14ftypqt  "), Some("video/quicktime"));
        assert_eq!(container(b"RIFF\0\0\0\0WAVEfmt "), Some("audio/wav"));
        assert_eq!(container(b"ID3\x04"), Some("audio/mpeg"));
        assert_eq!(container(&[0xff, 0xfb, 0x90]), Some("audio/mpeg"));
        assert_eq!(container(&[0xff, 0xf1, 0x50]), Some("audio/aac"));
        // A playlist names other files; nothing hands it over.
        assert_eq!(container(b"#EXTM3U\nhttps://example.invalid/a.ts"), None);
        assert_eq!(container(b"RIFF"), None);
        assert_eq!(container(b""), None);
    }

    #[test]
    fn player_control_names_are_in_every_language() {
        for id in [
            "timeline.mediaPlayerPlay",
            "timeline.mediaPlayerPause",
            "timeline.mediaPlayerMute",
            "timeline.mediaPlayerUnmute",
            "timeline.mediaPlayerSeek",
            "timeline.mediaPlayerVolume",
        ] {
            crate::i18n::assert_in_every_catalogue(id);
        }
    }

    #[test]
    fn large_files_are_not_played_here() {
        assert!(fits(None));
        assert!(fits(Some(MAX_BYTES)));
        assert!(!fits(Some(MAX_BYTES + 1)));
    }
}
