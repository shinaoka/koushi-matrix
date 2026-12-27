//! Desktop attention: the Dock badge, the alert sound and banners. Core decides
//! what deserves attention, for every account and only once
//! (`koushi_core::attention_delivery`); this module only draws and plays it.
//!
//! macOS shows banners only for an application bundle that the user allowed to
//! (`scripts/bundle-macos.sh`); a bare binary has the badge and the sound.
//! Linux uses the session bus. Other platforms report no support.

use std::{
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

use futures::{channel::oneshot, future::Either};
use koushi_gpui_bridge::{
    accounts::AccountTabId,
    state::{NativeAttentionSoundOutcome, NativeNotificationPayload},
};

use crate::notification_permission::Permission;

#[cfg(target_os = "macos")]
pub(crate) use platform::{ActivationObserver, observe_activation};
pub use platform::{ask_permission, open_system_settings, permission, play_sound, set_badge};
pub(crate) use platform::{load_suppression, save_suppression};

/// A banner nobody read in time stays this long after its room was read.
const READABLE: Duration = Duration::from_secs(5);
/// Banners whose click is awaited; the oldest makes room.
const MAX_WAITING: usize = 64;

enum Withdrawal {
    Close,
    #[cfg(target_os = "linux")]
    Replaced,
}

struct Waiting {
    tab: AccountTabId,
    shown: Instant,
    withdraw: oneshot::Sender<Withdrawal>,
    delayed: Option<Arc<()>>,
    #[cfg(target_os = "linux")]
    room: u32,
    #[cfg(target_os = "linux")]
    slot: platform::Slot,
}

static WAITING: Mutex<Vec<Waiting>> = Mutex::new(Vec::new());

/// Shows a banner until it is answered or withdrawn. Whether it was clicked.
pub fn show(tab: AccountTabId, payload: NativeNotificationPayload) -> impl Future<Output = bool> {
    // Register before spawning so a clear cannot overtake an in-flight Notify.
    #[cfg(target_os = "linux")]
    let room = platform::room_key(tab.as_str(), &payload.target.room_id);
    #[cfg(target_os = "linux")]
    let slot;
    let (withdraw, withdrawn) = oneshot::channel();
    {
        let mut waiting = WAITING.lock().unwrap();
        waiting.retain(|banner| !banner.withdraw.is_canceled());
        #[cfg(target_os = "linux")]
        {
            slot = if let Some(i) = waiting.iter().position(|w| w.tab == tab && w.room == room) {
                // The replacement owns the same server id. Stop listening without closing it.
                let old = waiting.remove(i);
                let _ = old.withdraw.send(Withdrawal::Replaced);
                old.slot
            } else {
                platform::Slot::default()
            };
        }
        if waiting.len() >= MAX_WAITING {
            let _ = waiting.remove(0).withdraw.send(Withdrawal::Close);
        }
        waiting.push(Waiting {
            tab,
            shown: Instant::now(),
            withdraw,
            delayed: None,
            #[cfg(target_os = "linux")]
            room,
            #[cfg(target_os = "linux")]
            slot: slot.clone(),
        });
    }
    async move {
        let mut withdrawn = withdrawn;
        #[cfg(target_os = "linux")]
        let posted = platform::post(&slot, room, payload, &mut withdrawn).await;
        #[cfg(not(target_os = "linux"))]
        if !matches!(withdrawn.try_recv(), Ok(None)) {
            return false;
        }
        #[cfg(not(target_os = "linux"))]
        let posted = platform::Banner::post(payload.title, payload.body).await;
        let Some(banner) = posted else {
            return false;
        };
        let id = banner.id();
        match futures::future::select(withdrawn, Box::pin(banner.clicked())).await {
            Either::Right((clicked, _)) => clicked,
            Either::Left((Ok(Withdrawal::Close), _)) => {
                platform::remove(&id).await;
                false
            }
            Either::Left(_) => false,
        }
    }
}

/// Withdraws the banners of an account: at once when it may no longer show
/// anything, else once each could be read.
pub fn clear(tab: &AccountTabId, at_once: bool, cx: &gpui_kit::App) {
    withdraw(tab, at_once, |rest, token| {
        let timer = cx.background_executor().timer(rest);
        cx.background_executor()
            .spawn(async move {
                timer.await;
                expire(&token);
            })
            .detach();
    });
}

fn withdraw(tab: &AccountTabId, at_once: bool, mut schedule: impl FnMut(Duration, Arc<()>)) {
    let mut waiting = WAITING.lock().unwrap();
    for i in (0..waiting.len()).rev() {
        let banner = &mut waiting[i];
        if banner.tab != *tab {
            continue;
        }
        let rest = READABLE.saturating_sub(banner.shown.elapsed());
        if at_once || rest.is_zero() {
            let _ = waiting.remove(i).withdraw.send(Withdrawal::Close);
        } else if banner.delayed.is_none() {
            // Keep it addressable for sign-out or replacement during the grace period.
            let token = Arc::new(());
            banner.delayed = Some(token.clone());
            schedule(rest, token);
        }
    }
}

fn expire(token: &Arc<()>) {
    let mut waiting = WAITING.lock().unwrap();
    if let Some(i) = waiting
        .iter()
        .position(|w| w.delayed.as_ref().is_some_and(|t| Arc::ptr_eq(t, token)))
    {
        let _ = waiting.remove(i).withdraw.send(Withdrawal::Close);
    }
}

#[cfg(target_os = "macos")]
mod platform {
    use std::{
        cell::RefCell,
        sync::atomic::{AtomicU64, Ordering},
    };

    use objc2::{
        AnyThread as _,
        rc::Retained,
        runtime::{Bool, ProtocolObject},
    };
    use objc2_app_kit::{NSApplication, NSApplicationDidBecomeActiveNotification, NSSound};
    use objc2_foundation::{
        NSError, NSNotification, NSNotificationCenter, NSObjectProtocol, NSOperationQueue,
        NSString, NSUserDefaults,
    };
    use objc2_user_notifications::{
        UNAlertStyle, UNAuthorizationOptions, UNAuthorizationStatus, UNNotificationSetting,
        UNNotificationSettings, UNUserNotificationCenter,
    };

    use super::{NativeAttentionSoundOutcome as Outcome, Permission};
    use crate::notification_permission::Status;
    use futures::channel::oneshot;
    use koushi_gpui_bridge::diagnostics::{
        DiagnosticEvent, DiagnosticField, DiagnosticLevel, record,
    };

    pub struct ActivationObserver(Retained<ProtocolObject<dyn NSObjectProtocol>>);

    impl Drop for ActivationObserver {
        fn drop(&mut self) {
            // This is the token returned by the same notification center.
            unsafe { NSNotificationCenter::defaultCenter().removeObserver(self.0.as_ref()) };
        }
    }

    pub fn observe_activation() -> Option<(
        ActivationObserver,
        futures::channel::mpsc::UnboundedReceiver<()>,
    )> {
        mac_usernotifications::check_bundle().ok()?;
        let (send, received) = futures::channel::mpsc::unbounded();
        let callback = block2::RcBlock::new(move |_: std::ptr::NonNull<NSNotification>| {
            let _ = send.unbounded_send(());
        });
        // Cocoa copies the block and dispatches it on the main queue.
        let observer = unsafe {
            NSNotificationCenter::defaultCenter().addObserverForName_object_queue_usingBlock(
                Some(NSApplicationDidBecomeActiveNotification),
                None,
                Some(&NSOperationQueue::mainQueue()),
                &callback,
            )
        };
        Some((ActivationObserver(observer), received))
    }

    const SUPPRESSION: &str = "KoushiNotificationPermissionSuppression";

    pub fn load_suppression() -> u8 {
        if mac_usernotifications::check_bundle().is_err() {
            return 0;
        }
        NSUserDefaults::standardUserDefaults().integerForKey(&NSString::from_str(SUPPRESSION)) as u8
    }

    pub fn save_suppression(mask: u8) {
        if mac_usernotifications::check_bundle().is_ok() {
            NSUserDefaults::standardUserDefaults()
                .setInteger_forKey(mask.into(), &NSString::from_str(SUPPRESSION));
        }
    }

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
        tile.setShowsApplicationBadge(true);
        tile.setBadgeLabel(label.as_deref());
        tile.display();
        let applied = tile.badgeLabel() == label;
        record(
            DiagnosticEvent::new(
                if applied {
                    DiagnosticLevel::Info
                } else {
                    DiagnosticLevel::Warn
                },
                "desktop.native_badge",
                "apply_settled",
            )
            .field(DiagnosticField::boolean("applied", applied))
            .field(DiagnosticField::count("count", count)),
        );
    }

    /// Plays the alert sound chosen in System Settings. Call it on the main
    /// thread. The system stores nothing for its default, an empty text for
    /// "None", a path for a sound of the user's own, and a name otherwise.
    pub async fn play_sound() -> Outcome {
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

    /// What the system allows, noted for the diagnostics report.
    pub async fn permission() -> Permission {
        if mac_usernotifications::check_bundle().is_err() {
            return Permission::default();
        }
        let (send, received) = oneshot::channel();
        let send = std::sync::Mutex::new(Some(send));
        UNUserNotificationCenter::currentNotificationCenter()
            .getNotificationSettingsWithCompletionHandler(&block2::RcBlock::new(
                move |settings: std::ptr::NonNull<UNNotificationSettings>| {
                    // The framework owns these settings for the callback's lifetime.
                    let settings = unsafe { settings.as_ref() };
                    let status = match settings.authorizationStatus() {
                        UNAuthorizationStatus::Authorized | UNAuthorizationStatus::Provisional => {
                            Status::Allowed
                        }
                        UNAuthorizationStatus::Denied => Status::Denied,
                        UNAuthorizationStatus::NotDetermined => Status::Undecided,
                        _ => Status::Unknown,
                    };
                    let item = |setting| match setting {
                        UNNotificationSetting::Enabled => Some(true),
                        UNNotificationSetting::Disabled => Some(false),
                        _ => None,
                    };
                    let banner = item(settings.alertSetting()).and_then(|enabled| {
                        if !enabled {
                            return Some(false);
                        }
                        match settings.alertStyle() {
                            UNAlertStyle::None => Some(false),
                            UNAlertStyle::Banner | UNAlertStyle::Alert => Some(true),
                            _ => None,
                        }
                    });
                    let badge = settings.badgeSetting();
                    if let Some(send) = send.lock().unwrap().take() {
                        let _ = send.send((
                            Permission {
                                status,
                                items: [banner, item(settings.soundSetting()), item(badge)],
                            },
                            Some(badge),
                        ));
                    }
                },
            ));
        let (permission, badge) = received.await.unwrap_or_default();
        record(
            DiagnosticEvent::new(
                DiagnosticLevel::Info,
                "desktop.native_notification",
                "grant_read",
            )
            .field(DiagnosticField::token(
                "authorization",
                match permission.status {
                    Status::Allowed => "authorized",
                    Status::Denied => "denied",
                    Status::Undecided => "not_determined",
                    Status::Unknown => "unavailable",
                },
            ))
            .field(DiagnosticField::token(
                "badge_setting",
                match badge {
                    Some(UNNotificationSetting::Enabled) => "enabled",
                    Some(UNNotificationSetting::Disabled) => "disabled",
                    Some(UNNotificationSetting::NotSupported) => "not_supported",
                    _ => "unknown",
                },
            )),
        );
        permission
    }

    pub fn open_system_settings() {
        let _ = std::process::Command::new("/usr/bin/open")
            .arg("x-apple.systempreferences:com.apple.Notifications-Settings.extension")
            .spawn();
    }

    /// Asks for banners, sounds and the badge, and says what is allowed then.
    /// Does nothing for a bare binary; macOS shows its question only the first
    /// time.
    pub fn ask_permission() -> impl Future<Output = Permission> + 'static {
        let (answer, answered) = oneshot::channel::<()>();
        if mac_usernotifications::check_bundle().is_ok() {
            request(answer);
        }
        async move {
            // Dropped without an answer when there was nobody to ask.
            let _ = answered.await;
            permission().await
        }
    }

    fn request(answer: oneshot::Sender<()>) {
        let answer = std::cell::Cell::new(Some(answer));
        UNUserNotificationCenter::currentNotificationCenter()
            .requestAuthorizationWithOptions_completionHandler(
                UNAuthorizationOptions::Alert
                    | UNAuthorizationOptions::Sound
                    | UNAuthorizationOptions::Badge,
                &block2::RcBlock::new(move |_: Bool, _: *mut NSError| {
                    if let Some(answer) = answer.take() {
                        let _ = answer.send(());
                    }
                }),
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

#[cfg(target_os = "linux")]
#[path = "notifications/linux.rs"]
mod platform;

#[cfg(not(target_os = "macos"))]
mod unsupported_permissions {

    pub fn ask_permission() -> impl Future<Output = super::Permission> + 'static {
        permission()
    }

    pub async fn permission() -> super::Permission {
        super::Permission::default()
    }

    pub fn load_suppression() -> u8 {
        0
    }
    pub fn save_suppression(_: u8) {}
    pub fn open_system_settings() {}
}

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
mod platform {
    pub use super::unsupported_permissions::*;
    pub fn set_badge(_count: u64) {}

    /// No sound is played here; Core is told so.
    pub async fn play_sound() -> super::NativeAttentionSoundOutcome {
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

#[cfg(all(test, target_os = "linux"))]
mod linux_tests;
