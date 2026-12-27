//! An isolated bus exercises the actual wire types without touching the user's desktop.
use futures::{
    StreamExt as _,
    future::{Either, select},
};
use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
};
use zbus::{Connection, zvariant::OwnedValue};

use super::platform::{self, Banner};

const SERVICE: &str = "org.freedesktop.Notifications";
const PATH: &str = "/org/freedesktop/Notifications";

#[test]
fn linux_banner_round_trip() {
    if std::env::var_os("KOUSHI_TEST_PRIVATE_BUS").is_none() {
        let status = std::process::Command::new("dbus-run-session")
            .arg("--")
            .arg(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "notifications::linux_tests::linux_banner_round_trip",
            ])
            .env("KOUSHI_TEST_PRIVATE_BUS", "1")
            .status()
            .unwrap();
        assert!(status.success());
        return;
    }
    futures::executor::block_on(async {
        let timer = async_io::Timer::after(std::time::Duration::from_secs(10));
        assert!(matches!(
            select(Box::pin(exercise()), timer).await,
            Either::Left(_)
        ));
    });
}

#[derive(Clone)]
struct Server {
    closed: Arc<Mutex<Vec<u32>>>,
    sent: futures::channel::mpsc::UnboundedSender<u32>,
}

#[zbus::interface(name = "org.freedesktop.Notifications")]
impl Server {
    fn notify(
        &self,
        app: &str,
        replace: u32,
        icon: &str,
        title: &str,
        body: &str,
        actions: Vec<String>,
        hints: HashMap<String, OwnedValue>,
        timeout: i32,
    ) -> u32 {
        assert_eq!(app, crate::NAME);
        assert_eq!(icon, "koushi-desktop");
        assert_eq!(title, "Example");
        assert_eq!(body, "A &amp; &lt;b&gt;");
        assert_eq!(timeout, -1);
        assert_eq!(actions[0], "default");
        assert!(!actions[1].is_empty());
        // KDE bug 511472: never ask the notification daemon to play audio.
        assert!(bool::try_from(&hints["suppress-sound"]).unwrap());
        assert!(!hints.contains_key("sound-name"));
        assert!(!hints.contains_key("sound-file"));
        assert_eq!(<&str>::try_from(&hints["desktop-entry"]).unwrap(), "Koushi");
        self.sent.unbounded_send(replace).unwrap();
        42
    }

    fn close_notification(&self, number: u32) {
        self.closed.lock().unwrap().push(number);
    }
}

async fn post(key: u32) -> Banner {
    Banner::post(key, "Example".into(), "A & <b>".into(), None)
        .await
        .unwrap()
}

async fn exercise() {
    let (sent, mut events) = futures::channel::mpsc::unbounded();
    let server = Server {
        sent,
        closed: Arc::default(),
    };
    let bus = zbus::connection::Builder::session()
        .unwrap()
        .name(SERVICE)
        .unwrap()
        .serve_at(PATH, server.clone())
        .unwrap()
        .build()
        .await
        .unwrap();
    let key = platform::room_key("one", "room");
    assert_ne!(key, platform::room_key("two", "room"));
    assert_ne!(key, platform::room_key("one", "other"));
    let banner = post(key).await;
    for action in [(43u32, "default"), (42, "other")] {
        bus.emit_signal(None::<&str>, PATH, SERVICE, "ActionInvoked", &action)
            .await
            .unwrap();
    }
    bus.emit_signal(
        None::<&str>,
        PATH,
        SERVICE,
        "NotificationClosed",
        &(42u32, 2u32),
    )
    .await
    .unwrap();
    assert!(!banner.clicked().await);

    let banner = post(platform::room_key("one", "room")).await;
    bus.emit_signal(
        None::<&str>,
        PATH,
        SERVICE,
        "ActionInvoked",
        &(42u32, "default"),
    )
    .await
    .unwrap();
    assert!(banner.clicked().await);
    let banner = post(key).await;
    platform::remove(&banner.id()).await;
    assert_eq!(*server.closed.lock().unwrap(), [42]);
    for _ in 0..3 {
        assert_eq!(events.next().await, Some(key));
    }
    let tab = super::AccountTabId::from_string("one".into());
    let first = super::show(tab.clone(), payload());
    let (clicked, ()) = futures::future::join(first, async {
        assert_eq!(events.next().await, Some(key));
        let replacement = super::show(tab.clone(), payload());
        let (clicked, ()) = futures::future::join(replacement, async {
            assert_eq!(events.next().await, Some(42));
            super::withdraw(&tab, true, |_, _| unreachable!());
        })
        .await;
        assert!(!clicked);
    })
    .await;
    assert!(!clicked);
    assert_eq!(*server.closed.lock().unwrap(), [42, 42]);
    badges(&bus).await;
}

async fn badges(bus: &Connection) {
    let rule = zbus::MatchRule::builder()
        .msg_type(zbus::message::Type::Signal)
        .interface("com.canonical.Unity.LauncherEntry")
        .unwrap()
        .member("Update")
        .unwrap()
        .build();
    let mut signals = zbus::MessageStream::for_match_rule(rule, bus, None)
        .await
        .unwrap();
    for count in [7, 0] {
        platform::set_badge(count).await;
        let signal = signals.next().await.unwrap().unwrap();
        let (app, props): (String, HashMap<String, OwnedValue>) =
            signal.body().deserialize().unwrap();
        assert_eq!(app, "application://Koushi.desktop");
        assert_eq!(i64::try_from(&props["count"]).unwrap(), count as i64);
        assert_eq!(bool::try_from(&props["count-visible"]).unwrap(), count != 0);
    }
}

#[test]
fn player_outcomes_reflect_the_child_exit_status() {
    use super::NativeAttentionSoundOutcome::*;
    futures::executor::block_on(async {
        let absent = ("/nonexistent/koushi-synthetic-player", &[][..]);
        assert_eq!(platform::play(&[absent]).await, Unsupported);
        let fails = ("false", &[][..]);
        let succeeds = ("true", &[][..]);
        assert_eq!(platform::play(&[absent, succeeds]).await, Played);
        assert_eq!(platform::play(&[fails, absent]).await, Failed);
        assert_eq!(platform::play(&[fails, succeeds]).await, Played);
    });
}

#[test]
fn a_delayed_clear_cannot_withdraw_a_replacement() {
    use super::{AccountTabId, WAITING};
    let tab = AccountTabId::from_string("synthetic".into());
    let show = || super::show(tab.clone(), payload());
    let first = show();
    let mut tokens = vec![];
    super::withdraw(&tab, false, |_, token| tokens.push(token));
    let second = show();
    assert!(!futures::executor::block_on(first));
    super::expire(&tokens.pop().unwrap());
    assert!(WAITING.lock().unwrap().iter().any(|w| w.tab == tab));
    super::withdraw(&tab, true, |_, _| panic!("expected immediate clear"));
    assert!(!futures::executor::block_on(second));
}

fn payload() -> super::NativeNotificationPayload {
    super::NativeNotificationPayload {
        title: "Example".into(),
        body: "A & <b>".into(),
        sender_avatar: None,
        target: koushi_state::NativeNotificationTarget {
            room_id: "room".into(),
            event_id: None,
            thread_root_event_id: None,
        },
    }
}
