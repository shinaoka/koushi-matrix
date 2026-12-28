//! Desktop attention: the taskbar/Dock badge, the alert sound and banners. Core
//! decides what deserves attention, for every account and only once
//! (`koushi_core::attention_delivery`); this module only draws and plays it.
//!
//! macOS shows banners only for an application bundle that the user allowed to
//! (`scripts/bundle-macos.sh`); a bare binary has the badge and the sound.
//! Windows shows toasts under the installed app's identity and an unread count
//! as a taskbar overlay icon. Linux uses the session bus. Other platforms
//! deliver nothing and say so.

use std::{
    future::Future,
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
    place: Place,
}

static WAITING: Mutex<Vec<Waiting>> = Mutex::new(Vec::new());

/// Where a banner appears. On Linux a room of an account has one place, which
/// its newer banner takes over; elsewhere every banner stands alone.
#[derive(Clone)]
struct Place {
    #[cfg(target_os = "linux")]
    room: u32,
    #[cfg(target_os = "linux")]
    slot: platform::Slot,
}

impl Place {
    #[cfg(target_os = "linux")]
    fn claim(waiting: &mut Vec<Waiting>, tab: &AccountTabId, room_id: &str) -> Self {
        let room = platform::room_key(tab.as_str(), room_id);
        if let Some(i) = waiting
            .iter()
            .position(|w| w.tab == *tab && w.place.room == room)
        {
            // The replacement owns the same server id. Stop listening without closing it.
            let old = waiting.remove(i);
            let _ = old.withdraw.send(Withdrawal::Replaced);
            return old.place;
        }
        Self {
            room,
            slot: platform::Slot::default(),
        }
    }

    #[cfg(not(target_os = "linux"))]
    fn claim(_: &mut Vec<Waiting>, _: &AccountTabId, _: &str) -> Self {
        Self {}
    }
}

/// The platform's banner surface, one implementation per operating system.
/// Kept private so tests can drive the routing below with a fake banner.
trait Banner: Sized {
    type Id;
    fn post(title: String, body: String) -> impl Future<Output = Option<Self>>;
    /// Posts at the banner's place, unless it was withdrawn before its turn.
    fn post_at(
        _place: &Place,
        payload: NativeNotificationPayload,
        withdrawn: &mut oneshot::Receiver<Withdrawal>,
    ) -> impl Future<Output = Option<Self>> {
        async move {
            if !matches!(withdrawn.try_recv(), Ok(None)) {
                return None;
            }
            Self::post(payload.title, payload.body).await
        }
    }
    fn id(&self) -> Self::Id;
    fn clicked(self) -> impl Future<Output = bool>;
    fn remove(id: &Self::Id) -> impl Future<Output = ()>;
}

/// Shows a banner until it is answered or withdrawn. Whether it was clicked.
pub fn show(tab: AccountTabId, payload: NativeNotificationPayload) -> impl Future<Output = bool> {
    show_banner::<platform::Banner>(tab, payload)
}

/// Not an `async fn`: the banner is registered by the call itself, before the
/// future is spawned, so a clear cannot overtake a banner still being posted.
fn show_banner<B: Banner>(
    tab: AccountTabId,
    payload: NativeNotificationPayload,
) -> impl Future<Output = bool> {
    let (withdraw, mut withdrawn) = oneshot::channel();
    let place = {
        let mut waiting = WAITING.lock().unwrap();
        waiting.retain(|banner| !banner.withdraw.is_canceled());
        let place = Place::claim(&mut waiting, &tab, &payload.target.room_id);
        if waiting.len() >= MAX_WAITING {
            let _ = waiting.remove(0).withdraw.send(Withdrawal::Close);
        }
        waiting.push(Waiting {
            tab,
            shown: Instant::now(),
            withdraw,
            delayed: None,
            #[cfg(target_os = "linux")]
            place: place.clone(),
        });
        place
    };
    async move {
        let Some(banner) = B::post_at(&place, payload, &mut withdrawn).await else {
            return false;
        };
        let id = banner.id();
        match futures::future::select(withdrawn, Box::pin(banner.clicked())).await {
            Either::Right((clicked, _)) => clicked,
            Either::Left((Ok(Withdrawal::Close), _)) => {
                B::remove(&id).await;
                false
            }
            Either::Left(_) => false,
        }
    }
}

/// Withdraws the banners of an account: at once when it may no longer show
/// anything, else once each could be read.
pub fn clear(tab: &AccountTabId, at_once: bool, cx: &gpui_kit::App) {
    clear_banners(tab, at_once, cx);
}

fn clear_banners(tab: &AccountTabId, at_once: bool, cx: &gpui_kit::App) {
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

    impl super::Banner for Banner {
        type Id = String;

        async fn post(title: String, body: String) -> Option<Self> {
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

        fn id(&self) -> String {
            self.0.notification_id().to_owned()
        }

        async fn clicked(self) -> bool {
            let response = self.0.response().await;
            response.is_ok_and(|response| response.is_default_action())
        }

        async fn remove(id: &String) {
            mac_usernotifications::cancel_pending(id).await;
            mac_usernotifications::close_delivered(id).await;
        }
    }
}

#[cfg(target_os = "linux")]
#[path = "notifications/linux.rs"]
mod platform;

#[cfg(not(any(target_os = "macos", windows)))]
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

#[cfg(not(any(target_os = "macos", target_os = "linux", windows)))]
mod platform {
    pub use super::unsupported_permissions::*;
    pub fn set_badge(_count: u64) {}

    /// No sound is played here; Core is told so.
    pub async fn play_sound() -> super::NativeAttentionSoundOutcome {
        super::NativeAttentionSoundOutcome::Unsupported
    }

    pub struct Banner;

    impl super::Banner for Banner {
        type Id = String;

        async fn post(_title: String, _body: String) -> Option<Self> {
            None
        }

        fn id(&self) -> String {
            String::new()
        }

        async fn clicked(self) -> bool {
            false
        }

        async fn remove(_id: &String) {}
    }
}

#[cfg(windows)]
mod platform {
    use std::{
        collections::HashMap,
        ffi::c_void,
        future::Future,
        ptr::null_mut,
        sync::{
            Mutex, OnceLock,
            atomic::{AtomicBool, AtomicU64, Ordering},
        },
        time::Duration,
    };

    use futures::{StreamExt as _, channel::mpsc};
    use windows::{
        Data::Xml::Dom::XmlDocument,
        Foundation::TypedEventHandler,
        UI::Notifications::{
            NotificationSetting, ToastDismissalReason, ToastDismissedEventArgs, ToastNotification,
            ToastNotificationManager, ToastNotifier,
        },
        Win32::{
            Foundation::{HWND, LPARAM},
            Graphics::Gdi::{
                BI_RGB, BITMAPINFO, BITMAPINFOHEADER, CreateBitmap, CreateDIBSection,
                DIB_RGB_COLORS, DeleteObject,
            },
            System::{
                Com::{
                    CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance,
                    CoInitializeEx, CoUninitialize,
                },
                Diagnostics::Debug::MessageBeep,
                WinRT::{RO_INIT_MULTITHREADED, RoInitialize, RoUninitialize},
            },
            UI::{
                Shell::{ITaskbarList3, ShellExecuteW, TaskbarList},
                WindowsAndMessaging::{
                    CreateIconIndirect, DestroyIcon, EnumWindows, GW_OWNER, GetWindow,
                    GetWindowTextLengthW, GetWindowThreadProcessId, HICON, ICONINFO,
                    IsWindowVisible, MESSAGEBOX_STYLE, SW_SHOWNORMAL,
                },
            },
        },
        core::{BOOL, HSTRING, IInspectable, PCWSTR},
    };

    use super::{NativeAttentionSoundOutcome as Outcome, Permission};
    use crate::notification_permission::Status;

    /// The installed application's AppUserModelID, the Tauri client's identifier.
    const APP_ID: &str = "chat.koushi.desktop";
    /// Where an unbundled development build may send a toast.
    const POWERSHELL_APP_ID: &str =
        "{1AC14E77-02E7-4E5D-B744-2EB1AE5198B7}\\WindowsPowerShell\\v1.0\\powershell.exe";
    const GROUP: &str = "koushi";

    fn app_id() -> &'static str {
        if crate::OFFICIAL {
            APP_ID
        } else {
            POWERSHELL_APP_ID
        }
    }

    /// Initializes the Windows Runtime for one call and balances it on drop.
    struct WinRt(bool);

    impl WinRt {
        fn init() -> Self {
            Self(unsafe { RoInitialize(RO_INIT_MULTITHREADED).is_ok() })
        }
    }

    impl Drop for WinRt {
        fn drop(&mut self) {
            if self.0 {
                unsafe { RoUninitialize() };
            }
        }
    }

    /// Initializes COM for one taskbar call and balances it on drop.
    struct Com(bool);

    impl Com {
        fn init() -> Self {
            let result = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
            Self(result.is_ok())
        }
    }

    impl Drop for Com {
        fn drop(&mut self) {
            if self.0 {
                unsafe { CoUninitialize() };
            }
        }
    }

    struct Posted {
        toast: ToastNotification,
        notifier: ToastNotifier,
        tag: String,
        app_id: String,
    }

    static POSTED: OnceLock<Mutex<HashMap<String, Posted>>> = OnceLock::new();
    static NEXT: AtomicU64 = AtomicU64::new(0);

    fn posted() -> &'static Mutex<HashMap<String, Posted>> {
        POSTED.get_or_init(|| Mutex::new(HashMap::new()))
    }

    fn discard(entry: Posted) {
        let _winrt = WinRt::init();
        let _ = entry.notifier.Hide(&entry.toast);
        if let Ok(history) = ToastNotificationManager::History() {
            let _ = history.RemoveGroupedTagWithId(
                &HSTRING::from(entry.tag.as_str()),
                &HSTRING::from(GROUP),
                &HSTRING::from(entry.app_id.as_str()),
            );
        }
    }

    async fn remove_banner(id: &str) {
        if let Some(entry) = posted().lock().unwrap().remove(id) {
            discard(entry);
        }
    }

    pub struct Banner {
        id: String,
        events: mpsc::UnboundedReceiver<bool>,
    }

    impl super::Banner for Banner {
        type Id = String;

        async fn post(title: String, body: String) -> Option<Self> {
            let _winrt = WinRt::init();
            let xml = toast_xml(&title, &body);
            let content = XmlDocument::new().ok()?;
            content.LoadXml(&HSTRING::from(xml.as_str())).ok()?;
            let toast = ToastNotification::CreateToastNotification(&content).ok()?;
            let tag = format!("k{:x}", NEXT.fetch_add(1, Ordering::Relaxed));
            let _ = toast.SetTag(&HSTRING::from(tag.as_str()));
            let _ = toast.SetGroup(&HSTRING::from(GROUP));
            let (events, receiver) = mpsc::unbounded();
            let activated = events.clone();
            let handler = TypedEventHandler::<ToastNotification, IInspectable>::new(move |_, _| {
                let _ = activated.unbounded_send(true);
                Ok(())
            });
            toast.Activated(&handler).ok()?;
            let dismissed = events;
            let handler = TypedEventHandler::<ToastNotification, ToastDismissedEventArgs>::new(
                move |_, args| {
                    // A toast that times out leaves the screen but stays in the
                    // Action Center; keep its click waiter alive for that copy.
                    let timed_out = args.as_ref().and_then(|args| args.Reason().ok())
                        == Some(ToastDismissalReason::TimedOut);
                    if !timed_out {
                        let _ = dismissed.unbounded_send(false);
                    }
                    Ok(())
                },
            );
            toast.Dismissed(&handler).ok()?;
            let app_id = app_id();
            let notifier =
                ToastNotificationManager::CreateToastNotifierWithId(&HSTRING::from(app_id)).ok()?;
            notifier.Show(&toast).ok()?;
            posted().lock().unwrap().insert(
                tag.clone(),
                Posted {
                    toast,
                    notifier,
                    tag: tag.clone(),
                    app_id: app_id.to_owned(),
                },
            );
            Some(Self {
                id: tag,
                events: receiver,
            })
        }

        fn id(&self) -> String {
            self.id.clone()
        }

        async fn clicked(mut self) -> bool {
            let clicked = self.events.next().await.unwrap_or(false);
            remove_banner(&self.id).await;
            clicked
        }

        async fn remove(id: &String) {
            remove_banner(id).await;
        }
    }

    fn toast_xml(title: &str, body: &str) -> String {
        format!(
            r#"<toast><visual><binding template="ToastGeneric"><text>{}</text><text>{}</text></binding></visual><audio silent="true"/></toast>"#,
            xml_escape(title),
            xml_escape(body)
        )
    }

    fn xml_escape(text: &str) -> String {
        let mut escaped = String::with_capacity(text.len());
        for ch in text.chars() {
            match ch {
                '&' => escaped.push_str("&amp;"),
                '<' => escaped.push_str("&lt;"),
                '>' => escaped.push_str("&gt;"),
                '"' => escaped.push_str("&quot;"),
                '\'' => escaped.push_str("&apos;"),
                '\t' | '\n' | '\r' => escaped.push(ch),
                ch if ch >= '\u{20}' && ch != '\u{fffe}' && ch != '\u{ffff}' => escaped.push(ch),
                _ => {}
            }
        }
        escaped
    }

    static DESIRED_COUNT: AtomicU64 = AtomicU64::new(0);
    static BADGE_GENERATION: AtomicU64 = AtomicU64::new(0);
    static RETRYING: AtomicBool = AtomicBool::new(false);
    static CURRENT_ICON: Mutex<Option<usize>> = Mutex::new(None);

    pub fn set_badge(count: u64) {
        DESIRED_COUNT.store(count, Ordering::Relaxed);
        BADGE_GENERATION.fetch_add(1, Ordering::Relaxed);
        apply_badge(count);
        schedule_badge_retry();
    }

    /// A window's taskbar button may not exist yet when the first count
    /// arrives, and an overlay sent before it is dropped. Keep trying in the
    /// background until two applies succeed so a new window's button gets the
    /// badge even if the count never changes again.
    fn schedule_badge_retry() {
        if RETRYING
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .is_err()
        {
            return;
        }
        let spawned = std::thread::Builder::new()
            .name("koushi-taskbar-badge".into())
            .spawn(|| {
                let mut last = BADGE_GENERATION.load(Ordering::Relaxed);
                let mut successes = 0;
                for _ in 0..20 {
                    std::thread::sleep(Duration::from_millis(250));
                    let generation = BADGE_GENERATION.load(Ordering::Relaxed);
                    if apply_badge(DESIRED_COUNT.load(Ordering::Relaxed)) {
                        successes += 1;
                    } else {
                        successes = 0;
                    }
                    last = generation;
                    if successes >= 2 && BADGE_GENERATION.load(Ordering::Relaxed) == last {
                        break;
                    }
                }
                RETRYING.store(false, Ordering::Release);
                if BADGE_GENERATION.load(Ordering::Relaxed) != last {
                    schedule_badge_retry();
                }
            });
        if spawned.is_err() {
            RETRYING.store(false, Ordering::Release);
        }
    }

    fn apply_badge(count: u64) -> bool {
        let Some(hwnd) = main_window() else {
            return false;
        };
        let _com = Com::init();
        let Ok(taskbar): Result<ITaskbarList3, _> =
            (unsafe { CoCreateInstance(&TaskbarList, None, CLSCTX_INPROC_SERVER) })
        else {
            return false;
        };
        if unsafe { taskbar.HrInit() }.is_err() {
            return false;
        }
        let mut current = CURRENT_ICON.lock().unwrap();
        if count == 0 {
            let cleared =
                unsafe { taskbar.SetOverlayIcon(hwnd, HICON::default(), PCWSTR::null()) }.is_ok();
            if cleared && let Some(old) = current.take() {
                unsafe {
                    let _ = DestroyIcon(HICON(old as *mut c_void));
                };
            }
            return cleared;
        }
        let Some(icon) = draw_badge(&badge_text(count)) else {
            return false;
        };
        let description = crate::i18n::tf("room.unreadCount", &[("count", &count.to_string())]);
        let description: Vec<u16> = description
            .encode_utf16()
            .chain(std::iter::once(0))
            .collect();
        let result =
            unsafe { taskbar.SetOverlayIcon(hwnd, icon, PCWSTR::from_raw(description.as_ptr())) };
        if result.is_ok() {
            if let Some(old) = current.replace(icon.0 as usize) {
                unsafe {
                    let _ = DestroyIcon(HICON(old as *mut c_void));
                };
            }
            true
        } else {
            unsafe {
                let _ = DestroyIcon(icon);
            };
            false
        }
    }

    fn badge_text(count: u64) -> String {
        if count > 99 {
            "99+".to_owned()
        } else {
            count.to_string()
        }
    }

    fn main_window() -> Option<HWND> {
        struct Search {
            pid: u32,
            found: Option<HWND>,
        }

        unsafe extern "system" fn visit(hwnd: HWND, lparam: LPARAM) -> BOOL {
            let search = unsafe { &mut *(lparam.0 as *mut Search) };
            let mut pid = 0u32;
            unsafe { GetWindowThreadProcessId(hwnd, Some(&mut pid as *mut u32)) };
            if pid != search.pid || !unsafe { IsWindowVisible(hwnd) }.as_bool() {
                return BOOL(1);
            }
            if let Ok(owner) = unsafe { GetWindow(hwnd, GW_OWNER) }
                && !owner.0.is_null()
            {
                return BOOL(1);
            }
            if unsafe { GetWindowTextLengthW(hwnd) } > 0 {
                search.found = Some(hwnd);
                return BOOL(0);
            }
            BOOL(1)
        }

        let mut search = Search {
            pid: std::process::id(),
            found: None,
        };
        unsafe {
            let _ = EnumWindows(Some(visit), LPARAM(&mut search as *mut Search as isize));
        }
        search.found
    }

    fn draw_badge(text: &str) -> Option<HICON> {
        const SIZE: usize = 32;
        let bmi = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: SIZE as i32,
                biHeight: -(SIZE as i32),
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut bits: *mut c_void = null_mut();
        let color =
            unsafe { CreateDIBSection(None, &bmi, DIB_RGB_COLORS, &mut bits, None, 0) }.ok()?;
        if bits.is_null() {
            unsafe {
                let _ = DeleteObject(color.into());
            };
            return None;
        }
        let pixels = unsafe { std::slice::from_raw_parts_mut(bits as *mut u32, SIZE * SIZE) };
        pixels.fill(0);
        let radius = 15.0f32;
        let center = SIZE as f32 / 2.0;
        for y in 0..SIZE {
            for x in 0..SIZE {
                let dx = x as f32 + 0.5 - center;
                let dy = y as f32 + 0.5 - center;
                if dx * dx + dy * dy <= radius * radius {
                    pixels[y * SIZE + x] = 0xFFD3_2F2F;
                }
            }
        }
        let chars: Vec<char> = text.chars().collect();
        let columns = chars.len() * 3 + chars.len().saturating_sub(1);
        let scale = match chars.len() {
            0 => 1,
            1 => 4,
            2 => 3,
            _ => 2,
        };
        let width = columns * scale;
        let height = 5 * scale;
        let start_x = SIZE.saturating_sub(width) / 2;
        let start_y = SIZE.saturating_sub(height) / 2;
        for (index, ch) in chars.iter().enumerate() {
            for (row, bits_row) in glyph(*ch).into_iter().enumerate() {
                for column in 0..3 {
                    if bits_row & (1 << (2 - column)) == 0 {
                        continue;
                    }
                    let x0 = start_x + (index * 4 + column) * scale;
                    let y0 = start_y + row * scale;
                    for dy in 0..scale {
                        for dx in 0..scale {
                            let x = x0 + dx;
                            let y = y0 + dy;
                            if x < SIZE && y < SIZE {
                                pixels[y * SIZE + x] = 0xFFFF_FFFF;
                            }
                        }
                    }
                }
            }
        }
        let mask_stride = SIZE.div_ceil(16) * 2;
        let mask_bits = vec![0u8; mask_stride * SIZE];
        let mask = unsafe {
            CreateBitmap(
                SIZE as i32,
                SIZE as i32,
                1,
                1,
                Some(mask_bits.as_ptr().cast()),
            )
        };
        if mask.0.is_null() {
            unsafe {
                let _ = DeleteObject(color.into());
            };
            return None;
        }
        let info = ICONINFO {
            fIcon: BOOL(1),
            xHotspot: 0,
            yHotspot: 0,
            hbmMask: mask,
            hbmColor: color,
        };
        let icon = unsafe { CreateIconIndirect(&info) };
        unsafe {
            let _ = DeleteObject(color.into());
            let _ = DeleteObject(mask.into());
        }
        icon.ok()
    }

    fn glyph(ch: char) -> [u8; 5] {
        match ch {
            '0' => [0b111, 0b101, 0b101, 0b101, 0b111],
            '1' => [0b010, 0b110, 0b010, 0b010, 0b111],
            '2' => [0b111, 0b001, 0b111, 0b100, 0b111],
            '3' => [0b111, 0b001, 0b111, 0b001, 0b111],
            '4' => [0b101, 0b101, 0b111, 0b001, 0b001],
            '5' => [0b111, 0b100, 0b111, 0b001, 0b111],
            '6' => [0b111, 0b100, 0b111, 0b101, 0b111],
            '7' => [0b111, 0b001, 0b001, 0b001, 0b001],
            '8' => [0b111, 0b101, 0b111, 0b101, 0b111],
            '9' => [0b111, 0b101, 0b111, 0b001, 0b111],
            '+' => [0b000, 0b010, 0b111, 0b010, 0b000],
            _ => [0; 5],
        }
    }

    /// What the system allows for this app, noted for the diagnostics report.
    pub async fn permission() -> Permission {
        let _winrt = WinRt::init();
        let setting = ToastNotificationManager::CreateToastNotifierWithId(&HSTRING::from(app_id()))
            .and_then(|notifier| notifier.Setting());
        match setting {
            Ok(setting) => Permission {
                status: Status::Allowed,
                // Only toasts follow this setting; the sound and taskbar overlay do not.
                items: [
                    Some(setting == NotificationSetting::Enabled),
                    Some(true),
                    Some(true),
                ],
            },
            Err(_) => Permission::default(),
        }
    }

    pub fn ask_permission() -> impl Future<Output = super::Permission> + 'static {
        permission()
    }

    pub fn open_system_settings() {
        let uri: Vec<u16> = "ms-settings:notifications\0".encode_utf16().collect();
        unsafe {
            let _ = ShellExecuteW(
                None,
                windows::core::w!("open"),
                PCWSTR::from_raw(uri.as_ptr()),
                PCWSTR::null(),
                PCWSTR::null(),
                SW_SHOWNORMAL,
            );
        }
    }

    pub async fn play_sound() -> Outcome {
        match unsafe { MessageBeep(MESSAGEBOX_STYLE(u32::MAX)) } {
            Ok(()) => Outcome::Played,
            Err(_) => Outcome::Failed,
        }
    }

    fn suppression_path() -> Option<std::path::PathBuf> {
        dirs::data_local_dir().map(|dir| dir.join("koushi-gpui").join("notification-suppression"))
    }

    pub fn load_suppression() -> u8 {
        if cfg!(test) {
            return 0;
        }
        suppression_path()
            .and_then(|path| std::fs::read_to_string(path).ok())
            .and_then(|text| text.trim().parse().ok())
            .unwrap_or(0)
    }

    pub fn save_suppression(mask: u8) {
        if cfg!(test) {
            return;
        }
        let Some(path) = suppression_path() else {
            return;
        };
        if let Some(dir) = path.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        let _ = std::fs::write(path, mask.to_string());
    }
}

#[cfg(test)]
mod tests {
    use std::{
        cell::RefCell,
        sync::{
            Arc, Mutex as StdMutex,
            atomic::{AtomicU64, Ordering},
        },
    };

    use futures::channel::oneshot;
    use gpui_kit::TestAppContext;
    use koushi_gpui_bridge::state::{NativeNotificationPayload, NativeNotificationTarget};

    use super::*;

    static NEXT_ID: AtomicU64 = AtomicU64::new(1);

    thread_local! {
        static POSTED: RefCell<Vec<FakePosted>> = const { RefCell::new(Vec::new()) };
        static REMOVED: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) };
    }

    struct FakePosted {
        id: String,
        click: oneshot::Sender<bool>,
    }

    fn reset() {
        POSTED.with(|posted| posted.borrow_mut().clear());
        REMOVED.with(|removed| removed.borrow_mut().clear());
    }

    struct FakeBanner {
        id: String,
        click: Option<oneshot::Receiver<bool>>,
    }

    impl Banner for FakeBanner {
        type Id = String;

        async fn post(_title: String, _body: String) -> Option<Self> {
            let id = format!("fake-{}", NEXT_ID.fetch_add(1, Ordering::Relaxed));
            let (click, receiver) = oneshot::channel();
            POSTED.with(|posted| {
                posted.borrow_mut().push(FakePosted {
                    id: id.clone(),
                    click,
                })
            });
            Some(Self {
                id,
                click: Some(receiver),
            })
        }

        fn id(&self) -> String {
            self.id.clone()
        }

        async fn clicked(mut self) -> bool {
            let Some(click) = self.click.take() else {
                return false;
            };
            click.await.unwrap_or(false)
        }

        async fn remove(id: &String) {
            REMOVED.with(|removed| removed.borrow_mut().push(id.to_owned()));
        }
    }

    fn payload() -> NativeNotificationPayload {
        NativeNotificationPayload {
            title: "Message in Room".into(),
            body: "Alice: hello".into(),
            sender_avatar: None,
            target: NativeNotificationTarget {
                room_id: "!room:example.invalid".into(),
                event_id: None,
                thread_root_event_id: None,
            },
        }
    }

    fn start_show(cx: &mut TestAppContext, tab: AccountTabId) -> Arc<StdMutex<Option<bool>>> {
        let result = Arc::new(StdMutex::new(None));
        let slot = result.clone();
        cx.foreground_executor()
            .spawn(async move {
                let clicked = show_banner::<FakeBanner>(tab, payload()).await;
                *slot.lock().unwrap() = Some(clicked);
            })
            .detach();
        result
    }

    #[gpui::test]
    fn a_clicked_banner_is_routed_back_to_its_account(cx: &mut TestAppContext) {
        reset();
        cx.executor().allow_parking();
        let tab = AccountTabId::from_string("click".into());
        let result = start_show(cx, tab);
        cx.run_until_parked();
        let posted = POSTED.with(|posted| posted.borrow_mut().remove(0));
        posted.click.send(true).unwrap();
        cx.run_until_parked();
        assert_eq!(*result.lock().unwrap(), Some(true));
        REMOVED.with(|removed| assert!(removed.borrow().is_empty()));
    }

    #[gpui::test]
    fn reading_the_room_withdraws_the_banner(cx: &mut TestAppContext) {
        reset();
        cx.executor().allow_parking();
        let tab = AccountTabId::from_string("read".into());
        let result = start_show(cx, tab.clone());
        cx.run_until_parked();
        let id = POSTED.with(|posted| posted.borrow()[0].id.clone());
        cx.update(|cx| clear_banners(&tab, false, cx));
        cx.run_until_parked();
        REMOVED.with(|removed| assert!(removed.borrow().is_empty()));
        assert_eq!(*result.lock().unwrap(), None);
        cx.executor().advance_clock(READABLE);
        cx.run_until_parked();
        REMOVED.with(|removed| assert_eq!(*removed.borrow(), vec![id]));
        assert_eq!(*result.lock().unwrap(), Some(false));
    }

    #[gpui::test]
    fn a_banner_cleared_before_its_turn_is_never_posted(cx: &mut TestAppContext) {
        reset();
        let tab = AccountTabId::from_string("early".into());
        // Registered by the call, although nothing has polled it yet.
        let shown = show_banner::<FakeBanner>(tab.clone(), payload());
        cx.update(|cx| clear_banners(&tab, true, cx));
        assert!(!futures::executor::block_on(shown));
        POSTED.with(|posted| assert!(posted.borrow().is_empty()));
        REMOVED.with(|removed| assert!(removed.borrow().is_empty()));
    }

    #[gpui::test]
    fn a_late_withdrawal_leaves_the_newer_banner(cx: &mut TestAppContext) {
        reset();
        cx.executor().allow_parking();
        let tab = AccountTabId::from_string("late".into());
        let older = start_show(cx, tab.clone());
        cx.run_until_parked();
        cx.update(|cx| clear_banners(&tab, false, cx));
        let newer = start_show(cx, tab.clone());
        cx.run_until_parked();
        let id = POSTED.with(|posted| posted.borrow()[1].id.clone());
        cx.executor().advance_clock(READABLE);
        cx.run_until_parked();
        assert_eq!(*older.lock().unwrap(), Some(false));
        assert_eq!(*newer.lock().unwrap(), None);
        REMOVED.with(|removed| assert!(!removed.borrow().contains(&id)));
        cx.update(|cx| clear_banners(&tab, true, cx));
        cx.run_until_parked();
        assert_eq!(*newer.lock().unwrap(), Some(false));
        REMOVED.with(|removed| assert!(removed.borrow().contains(&id)));
    }

    #[gpui::test]
    fn clearing_an_account_leaves_other_accounts_banners(cx: &mut TestAppContext) {
        reset();
        cx.executor().allow_parking();
        let one = AccountTabId::from_string("one".into());
        let two = AccountTabId::from_string("two".into());
        let result_one = start_show(cx, one.clone());
        let result_two = start_show(cx, two);
        cx.run_until_parked();
        let ids: Vec<String> = POSTED.with(|posted| {
            posted
                .borrow()
                .iter()
                .map(|posted| posted.id.clone())
                .collect()
        });
        cx.update(|cx| clear_banners(&one, true, cx));
        cx.run_until_parked();
        REMOVED.with(|removed| assert_eq!(*removed.borrow(), vec![ids[0].clone()]));
        assert_eq!(*result_one.lock().unwrap(), Some(false));
        assert_eq!(*result_two.lock().unwrap(), None);
        let second = POSTED.with(|posted| {
            let mut posted = posted.borrow_mut();
            let index = posted
                .iter()
                .position(|entry| entry.id == ids[1])
                .expect("the second banner was posted");
            posted.remove(index)
        });
        second.click.send(false).unwrap();
        cx.run_until_parked();
        assert_eq!(*result_two.lock().unwrap(), Some(false));
    }
}

#[cfg(all(test, target_os = "linux"))]
mod linux_tests;
