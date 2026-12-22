//! Desktop attention: the Dock badge, the alert sound and banners. Core decides
//! what deserves attention, for every account and only once
//! (`koushi_core::attention_delivery`); this module only draws and plays it.
//!
//! macOS: the Dock badge and the sound work for any binary. Banners go through
//! the legacy user-notification centre, which does not need a bundle but is
//! attributed to a stand-in application. Other platforms deliver nothing and
//! say so.

use std::sync::atomic::{AtomicU64, Ordering};

use futures::channel::oneshot;
use koushi_gpui_bridge::state::{NativeAttentionSoundOutcome, NativeNotificationPayload};

pub use platform::{clear, play_sound, set_badge};

/// Banners whose click is awaited, each on a thread of its own.
static WAITING: AtomicU64 = AtomicU64::new(0);

/// Shows a banner. Resolves to whether it was clicked.
pub fn show(payload: &NativeNotificationPayload) -> impl Future<Output = bool> + 'static {
    let (clicked, waiting) = oneshot::channel();
    if WAITING.load(Ordering::Relaxed) < 4 {
        WAITING.fetch_add(1, Ordering::Relaxed);
        platform::banner(payload.title.clone(), payload.body.clone(), move |yes| {
            WAITING.fetch_sub(1, Ordering::Relaxed);
            let _ = clicked.send(yes);
        });
    }
    async move { waiting.await.unwrap_or(false) }
}

#[cfg(target_os = "macos")]
mod platform {
    use std::cell::RefCell;

    use objc2::{AnyThread as _, rc::Retained};
    use objc2_app_kit::{NSApplication, NSSound};
    use objc2_foundation::{NSString, NSUserDefaults};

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

    /// Posts a banner from a helper thread; `done(true)` when it was clicked.
    pub fn banner(title: String, body: String, done: impl FnOnce(bool) + Send + 'static) {
        std::thread::spawn(move || {
            let mut options = mac_notification_sys::Notification::new();
            options.wait_for_click(true);
            let response =
                mac_notification_sys::send_notification(&title, None, &body, Some(&options));
            done(matches!(
                response,
                Ok(mac_notification_sys::NotificationResponse::Click)
            ));
        });
    }

    /// The legacy centre cannot take back a banner that is still waited for;
    /// they leave by themselves.
    pub fn clear() {}
}

#[cfg(not(target_os = "macos"))]
mod platform {
    pub fn set_badge(_count: u64) {}

    /// No sound is played here; Core is told so.
    pub fn play_sound() -> super::NativeAttentionSoundOutcome {
        super::NativeAttentionSoundOutcome::Unsupported
    }

    pub fn banner(_title: String, _body: String, done: impl FnOnce(bool) + Send + 'static) {
        done(false);
    }

    pub fn clear() {}
}
