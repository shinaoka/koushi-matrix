//! The player and the book of players, over an engine that plays nothing.

extern crate gpui_kit as gpui;

use std::{
    cell::{Cell, RefCell},
    collections::HashSet,
    rc::Rc,
    time::Duration,
};

use futures::channel::mpsc;
use gpui_kit::{
    AppContext as _, Entity, Focusable as _, TestAppContext,
    component::Root,
    test::{TestQueryExt as _, TestWindowExt as _},
};
use koushi_gpui_bridge::state::LocaleSettings;
use koushi_gpui_client::{
    i18n,
    player::{Engine, Frame, Kind, Player, Players, Poll, Status},
};

#[derive(Default)]
struct Log {
    plays: u32,
    pauses: u32,
    seeks: Vec<Duration>,
    volume: Option<f32>,
    muted: Option<bool>,
    dropped: u32,
}

struct Fake {
    log: Rc<RefCell<Log>>,
    poll: Rc<Cell<Poll>>,
}

impl Engine for Fake {
    fn play(&mut self) {
        self.log.borrow_mut().plays += 1;
    }
    fn pause(&mut self) {
        self.log.borrow_mut().pauses += 1;
    }
    fn seek(&mut self, to: Duration) {
        self.log.borrow_mut().seeks.push(to);
    }
    fn set_volume(&mut self, volume: f32) {
        self.log.borrow_mut().volume = Some(volume);
    }
    fn set_muted(&mut self, muted: bool) {
        self.log.borrow_mut().muted = Some(muted);
    }
    fn poll(&mut self) -> Poll {
        self.poll.get()
    }
    fn frame(&mut self) -> Option<Frame> {
        None
    }
}

impl Drop for Fake {
    fn drop(&mut self) {
        self.log.borrow_mut().dropped += 1;
    }
}

struct Rig {
    player: Entity<Player>,
    log: Rc<RefCell<Log>>,
    poll: Rc<Cell<Poll>>,
    news: mpsc::UnboundedSender<()>,
}

const READY: Poll = Poll {
    status: Status::Ready,
    position: Duration::ZERO,
    duration: Some(Duration::from_secs(12)),
    ended: false,
};

fn rig(cx: &mut TestAppContext, first: Poll) -> Rig {
    cx.update(gpui_kit::init);
    let log = Rc::new(RefCell::new(Log::default()));
    let poll = Rc::new(Cell::new(first));
    let (news, rx) = mpsc::unbounded();
    let engine = Fake {
        log: log.clone(),
        poll: poll.clone(),
    };
    let player =
        cx.new(|cx| Player::with_engine(Box::new(engine), Kind::Audio, "sound".into(), rx, cx));
    Rig {
        player,
        log,
        poll,
        news,
    }
}

#[gpui_kit::test]
fn nothing_plays_until_asked_and_the_controls_reach_the_engine(cx: &mut TestAppContext) {
    let rig = rig(cx, READY);
    assert_eq!(rig.log.borrow().plays, 0);
    assert!(!cx.read(|cx| rig.player.read(cx).is_playing()));

    rig.player.update(cx, |p, cx| assert!(p.key("space", cx)));
    assert_eq!(rig.log.borrow().plays, 1);
    assert!(cx.read(|cx| rig.player.read(cx).is_playing()));
    rig.player.update(cx, |p, cx| assert!(p.key("space", cx)));
    assert_eq!(rig.log.borrow().pauses, 1);
    assert!(!cx.read(|cx| rig.player.read(cx).is_playing()));

    // Arrows move by five seconds, held between the start and the end.
    rig.player.update(cx, |p, cx| p.key("right", cx));
    rig.player.update(cx, |p, cx| p.key("right", cx));
    rig.player.update(cx, |p, cx| p.key("right", cx));
    rig.player.update(cx, |p, cx| p.key("left", cx));
    assert_eq!(
        rig.log.borrow().seeks,
        [5, 10, 12, 7].map(Duration::from_secs)
    );
    rig.player.update(cx, |p, cx| p.seek(Duration::ZERO, cx));
    rig.player.update(cx, |p, cx| p.key("left", cx));
    assert_eq!(rig.log.borrow().seeks.last(), Some(&Duration::ZERO));

    rig.player.update(cx, |p, cx| p.set_volume(3., cx));
    assert_eq!(rig.log.borrow().volume, Some(1.));
    rig.player.update(cx, |p, cx| p.key("m", cx));
    assert_eq!(rig.log.borrow().muted, Some(true));
    assert!(!rig.player.update(cx, |p, cx| p.key("x", cx)));
}

#[gpui_kit::test]
fn a_player_asked_to_play_while_loading_starts_when_ready(cx: &mut TestAppContext) {
    let rig = rig(cx, Poll::LOADING);
    rig.player.update(cx, |p, cx| p.play(cx));
    assert_eq!(rig.log.borrow().plays, 0);
    // Seeking a file that is not there yet does nothing.
    rig.player
        .update(cx, |p, cx| p.seek(Duration::from_secs(3), cx));
    assert!(rig.log.borrow().seeks.is_empty());

    rig.poll.set(READY);
    rig.news.unbounded_send(()).unwrap();
    cx.run_until_parked();
    assert_eq!(rig.log.borrow().plays, 1);
    assert!(cx.read(|cx| rig.player.read(cx).is_playing()));
}

#[gpui_kit::test]
fn the_end_stops_playing_and_play_again_starts_over(cx: &mut TestAppContext) {
    let rig = rig(cx, READY);
    rig.player.update(cx, |p, cx| p.play(cx));
    rig.poll.set(Poll {
        position: Duration::from_secs(12),
        ended: true,
        ..READY
    });
    rig.news.unbounded_send(()).unwrap();
    cx.run_until_parked();
    assert!(!cx.read(|cx| rig.player.read(cx).is_playing()));
    rig.player.update(cx, |p, cx| p.play(cx));
    assert_eq!(rig.log.borrow().seeks, [Duration::ZERO]);
    assert!(cx.read(|cx| rig.player.read(cx).is_playing()));
}

#[gpui_kit::test]
fn playing_after_moving_to_the_end_starts_over(cx: &mut TestAppContext) {
    let rig = rig(cx, READY);
    rig.player
        .update(cx, |p, cx| p.seek(Duration::from_secs(12), cx));
    rig.player.update(cx, |p, cx| p.play(cx));
    assert_eq!(
        rig.log.borrow().seeks,
        [Duration::from_secs(12), Duration::ZERO]
    );
}

#[gpui_kit::test]
fn space_on_a_button_presses_it_and_nothing_else(cx: &mut TestAppContext) {
    let rig = rig(cx, READY);
    let player = rig.player.clone();
    let (_root, vcx) = cx.add_window_view(|window, cx| {
        window.focus(&player.focus_handle(cx), cx);
        Root::new(player.clone(), window, cx)
    });
    vcx.update(|window, cx| window.draw(cx).clear(cx));
    // Tab goes to the play button, then over the slider to the mute button.
    vcx.update(|window, cx| window.press("tab", cx));
    vcx.run_until_parked();
    vcx.update(|window, cx| window.draw(cx).clear(cx));
    vcx.update(|window, cx| window.press("space", cx));
    vcx.run_until_parked();
    let log = rig.log.borrow();
    assert_eq!((log.plays, log.pauses, log.muted), (1, 0, None));
}

#[gpui_kit::test]
fn a_file_the_system_cannot_play_never_plays(cx: &mut TestAppContext) {
    let rig = rig(
        cx,
        Poll {
            status: Status::Unsupported,
            ..Poll::LOADING
        },
    );
    rig.player.update(cx, |p, cx| p.play(cx));
    assert_eq!(rig.log.borrow().plays, 0);
    assert_eq!(
        cx.read(|cx| rig.player.read(cx).status()),
        Status::Unsupported
    );
}

#[gpui_kit::test]
fn dropping_the_player_stops_it_and_releases_the_engine_once(cx: &mut TestAppContext) {
    let rig = rig(cx, READY);
    rig.player.update(cx, |p, cx| p.play(cx));
    let Rig { player, log, .. } = rig;
    assert_eq!(log.borrow().dropped, 0);
    drop(player);
    cx.update(|_| ());
    assert_eq!(log.borrow().dropped, 1);
    assert!(log.borrow().pauses >= 1, "it was silenced before release");
}

#[gpui_kit::test]
fn one_player_sounds_at_a_time_and_a_row_that_leaves_takes_its_player(cx: &mut TestAppContext) {
    let (a, b) = (rig(cx, READY), rig(cx, READY));
    let (owner, other) = cx.update(|cx| {
        let first = cx.new(|_| ()).entity_id();
        let second = cx.new(|_| ()).entity_id();
        (first, second)
    });
    let sub = |cx: &mut TestAppContext| cx.update(|cx| cx.observe_new(|_: &mut (), _, _| {}));
    let mut book = Players::default();
    book.start(owner, "$a", a.player.clone(), sub(cx));
    assert_eq!(book.playing(), 1);
    // Another one starting lets the first go.
    book.start(owner, "$b", b.player.clone(), sub(cx));
    assert_eq!(book.playing(), 1);
    drop(a.player);
    cx.update(|_| ());
    assert_eq!(a.log.borrow().dropped, 1);
    assert_eq!(b.log.borrow().dropped, 0);

    // A message that is not among the visible ones, or another view's, is not kept.
    let visible: HashSet<String> = ["$c".to_owned()].into();
    assert!(
        !book.retain(other, &visible),
        "another view's rows are not its business"
    );
    assert!(book.retain(owner, &visible));
    drop(b.player);
    cx.update(|_| ());
    assert_eq!(b.log.borrow().dropped, 1);
    assert!(book.is_empty());

    // A wish to play stops what plays, and goes with its view.
    let c = rig(cx, READY);
    book.start(owner, "$d", c.player.clone(), sub(cx));
    book.want(other, "$e");
    assert_eq!(book.playing(), 0);
    assert!(book.release_owner(other));
    assert!(book.is_empty());
    drop(c.player);
    cx.update(|_| ());
    assert_eq!(c.log.borrow().dropped, 1);
}

#[gpui_kit::test]
fn the_controls_have_screen_reader_names_in_every_language(cx: &mut TestAppContext) {
    let rig = rig(cx, READY);
    let player = rig.player.clone();
    let (_root, vcx) = cx.add_window_view(|window, cx| {
        window.focus(&player.focus_handle(cx), cx);
        Root::new(player.clone(), window, cx)
    });
    for tag in ["en", "ja", "ko", "zh-Hans", "zh-Hant"] {
        let _ = i18n::set_locale(&LocaleSettings {
            language_tag: Some(tag.to_owned()),
            ..Default::default()
        });
        vcx.update(|window, cx| {
            window.draw(cx).clear(cx);
            assert_eq!(
                window.find("player-toggle").label(),
                Some(i18n::t("timeline.mediaPlayerPlay").as_ref()),
                "{tag}: play"
            );
            assert_eq!(
                window.find("player-mute").label(),
                Some(i18n::t("timeline.mediaPlayerMute").as_ref()),
                "{tag}: mute"
            );
            assert!(
                window
                    .try_find_by_label(&i18n::t("timeline.mediaPlayerSeek"))
                    .is_some(),
                "{tag}: seek"
            );
            assert!(
                window
                    .try_find_by_label(&i18n::t("timeline.mediaPlayerVolume"))
                    .is_some(),
                "{tag}: volume"
            );
        });
    }
    // The labels follow the state of the controls.
    let _ = i18n::set_locale(&LocaleSettings {
        language_tag: Some("en".into()),
        ..Default::default()
    });
    vcx.update(|window, cx| {
        window.click("player-toggle", cx);
        window.draw(cx).clear(cx);
        assert_eq!(
            window.find("player-toggle").label(),
            Some(i18n::t("timeline.mediaPlayerPause").as_ref())
        );
        window.click("player-mute", cx);
        window.draw(cx).clear(cx);
        assert_eq!(
            window.find("player-mute").label(),
            Some(i18n::t("timeline.mediaPlayerUnmute").as_ref())
        );
    });
    let _ = i18n::set_locale(&LocaleSettings::default());
}

#[gpui_kit::test]
fn the_controls_are_drawn_and_the_button_plays_and_pauses(cx: &mut TestAppContext) {
    let rig = rig(cx, READY);
    let player = rig.player.clone();
    let (_root, vcx) = cx.add_window_view(|window, cx| {
        window.focus(&player.focus_handle(cx), cx);
        Root::new(player.clone(), window, cx)
    });
    vcx.update(|window, cx| window.draw(cx).clear(cx));
    assert!(vcx.debug_bounds("player-time").is_some());
    vcx.update(|window, cx| window.click("player-toggle", cx));
    vcx.run_until_parked();
    assert_eq!(rig.log.borrow().plays, 1);
    vcx.update(|window, cx| window.click("player-toggle", cx));
    vcx.run_until_parked();
    assert_eq!(rig.log.borrow().pauses, 1);
}
