//! Desktop attention: the Dock badge, the alert sound and banners. Core decides
//! what deserves attention, for every account and only once
//! (`koushi_core::attention_delivery`); this module only draws and plays it.
//!
//! macOS shows banners only for an application bundle that the user allowed to
//! (`scripts/bundle-macos.sh`); a bare binary has the badge and the sound.
//! Other platforms deliver nothing and say so.

use std::{
    sync::Mutex,
    time::{Duration, Instant},
};

use futures::{channel::oneshot, future::Either};
use koushi_gpui_bridge::{
    accounts::AccountTabId,
    state::{NativeAttentionSoundOutcome, NativeNotificationPayload},
};

pub use platform::{ask_permission, play_sound, set_badge};

/// A banner nobody read in time stays this long after its room was read.
const READABLE: Duration = Duration::from_secs(5);
/// Banners whose click is awaited; the oldest makes room.
const MAX_WAITING: usize = 64;

struct Waiting {
    tab: AccountTabId,
    shown: Instant,
    withdraw: oneshot::Sender<()>,
}

static WAITING: Mutex<Vec<Waiting>> = Mutex::new(Vec::new());

/// Shows a banner until it is answered or withdrawn. Whether it was clicked.
pub async fn show(tab: AccountTabId, payload: NativeNotificationPayload) -> bool {
    let Some(banner) = platform::Banner::post(payload.title, payload.body).await else {
        return false;
    };
    let (withdraw, withdrawn) = oneshot::channel();
    {
        let mut waiting = WAITING.lock().unwrap();
        waiting.retain(|banner| !banner.withdraw.is_canceled());
        if waiting.len() >= MAX_WAITING {
            let _ = waiting.remove(0).withdraw.send(());
        }
        waiting.push(Waiting {
            tab,
            shown: Instant::now(),
            withdraw,
        });
    }
    let id = banner.id();
    match futures::future::select(Box::pin(banner.clicked()), withdrawn).await {
        Either::Left((clicked, _)) => clicked,
        Either::Right(_) => {
            platform::remove(&id).await;
            false
        }
    }
}

/// Withdraws the banners of an account: at once when it may no longer show
/// anything, else once each could be read.
pub fn clear(tab: &AccountTabId, at_once: bool, cx: &gpui_kit::App) {
    let mut waiting = WAITING.lock().unwrap();
    let (gone, kept) = std::mem::take(&mut *waiting)
        .into_iter()
        .partition(|banner| banner.tab == *tab);
    *waiting = kept;
    for banner in gone {
        let rest = READABLE.saturating_sub(banner.shown.elapsed());
        if at_once || rest.is_zero() {
            let _ = banner.withdraw.send(());
            continue;
        }
        let timer = cx.background_executor().timer(rest);
        cx.background_executor()
            .spawn(async move {
                timer.await;
                let _ = banner.withdraw.send(());
            })
            .detach();
    }
}

#[cfg(target_os = "macos")]
mod platform {
    use std::{
        cell::RefCell,
        sync::atomic::{AtomicU64, Ordering},
    };

    use objc2::{AnyThread as _, rc::Retained, runtime::Bool};
    use objc2_app_kit::{NSApplication, NSSound};
    use objc2_foundation::{NSError, NSString, NSUserDefaults};
    use objc2_user_notifications::{UNAuthorizationOptions, UNUserNotificationCenter};

    use super::NativeAttentionSoundOutcome as Outcome;

    thread_local! {
        // Playback stops when the sound is dropped.
        static PLAYING: RefCell<Option<Retained<NSSound>>> = const { RefCell::new(None) };
    }

    /// Sets the Dock tile's badge; 0 clears it. Runs on the main thread, as
    /// GPUI's foreground does.
    pub fn set_badge(count: u64) {
        let Some(marker) = objc2::MainThreadMarker::new() else {
            return;
        };
        let tile = NSApplication::sharedApplication(marker).dockTile();
        let label = (count > 0).then(|| NSString::from_str(&count.to_string()));
        tile.setBadgeLabel(label.as_deref());
    }

    /// Plays the alert sound chosen in System Settings. Call it on the main
    /// thread. The system stores nothing for its default, an empty text for
    /// "None", a path for a sound of the user's own, and a name otherwise.
    pub fn play_sound() -> Outcome {
        let setting = NSUserDefaults::standardUserDefaults()
            .stringForKey(&NSString::from_str("com.apple.sound.beep.sound"))
            .map(|value| value.to_string());
        let sound = match setting.as_deref() {
            Some("") => return Outcome::Failed,
            Some(path) if path.starts_with('/') => NSSound::initWithContentsOfFile_byReference(
                NSSound::alloc(),
                &NSString::from_str(path),
                true,
            ),
            name => NSSound::soundNamed(&NSString::from_str(name.unwrap_or("Funk"))),
        };
        let Some(sound) = sound else {
            return Outcome::Failed;
        };
        if !sound.play() {
            return Outcome::Failed;
        }
        PLAYING.set(Some(sound));
        Outcome::Played
    }

    /// Asks once for banners, sounds and the badge. Does nothing for a bare
    /// binary; macOS shows its question only the first time.
    pub fn ask_permission() {
        if mac_usernotifications::check_bundle().is_err() {
            return;
        }
        UNUserNotificationCenter::currentNotificationCenter()
            .requestAuthorizationWithOptions_completionHandler(
                UNAuthorizationOptions::Alert
                    | UNAuthorizationOptions::Sound
                    | UNAuthorizationOptions::Badge,
                &block2::RcBlock::new(|_: Bool, _: *mut NSError| {}),
            );
    }

    static NEXT: AtomicU64 = AtomicU64::new(0);

    pub struct Banner(mac_usernotifications::NotificationHandle);

    impl Banner {
        pub async fn post(title: String, body: String) -> Option<Self> {
            mac_usernotifications::check_bundle().ok()?;
            let id = format!(
                "koushi-gpui-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            );
            // Fails when the user did not allow banners.
            mac_usernotifications::Notification::new()
                .id(&id)
                .title(title)
                .message(body)
                .send()
                .await
                .ok()
                .map(Self)
        }

        pub fn id(&self) -> String {
            self.0.notification_id().to_owned()
        }

        pub async fn clicked(self) -> bool {
            let response = self.0.response().await;
            response.is_ok_and(|response| response.is_default_action())
        }
    }

    pub async fn remove(id: &str) {
        mac_usernotifications::cancel_pending(id).await;
        mac_usernotifications::close_delivered(id).await;
    }
}

#[cfg(not(target_os = "macos"))]
mod platform {
    pub fn set_badge(_count: u64) {}

    pub fn ask_permission() {}

    /// No sound is played here; Core is told so.
    pub fn play_sound() -> super::NativeAttentionSoundOutcome {
        super::NativeAttentionSoundOutcome::Unsupported
    }

    pub struct Banner;

    impl Banner {
        pub async fn post(_title: String, _body: String) -> Option<Self> {
            None
        }

        pub fn id(&self) -> String {
            String::new()
        }

        pub async fn clicked(self) -> bool {
            false
        }
    }

    pub async fn remove(_id: &str) {}
}
