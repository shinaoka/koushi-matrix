//! macOS desktop attention: Dock badge, alert sound, permission checks, and
//! `UNUserNotificationCenter` banners.

use std::{
    cell::RefCell,
    collections::{HashMap, HashSet},
    future::Future,
    pin::Pin,
    ptr::NonNull,
    sync::{
        Arc, Condvar, Mutex, OnceLock,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    task::{Context, Poll, Waker},
    time::Duration,
};

use block2::RcBlock;
use futures::{channel::oneshot, future::Either};
use koushi_gpui_bridge::diagnostics::{DiagnosticEvent, DiagnosticField, DiagnosticLevel, record};
use objc2::{
    AnyThread as _, define_class,
    rc::Retained,
    runtime::{Bool, ProtocolObject},
};
use objc2_app_kit::{NSApplication, NSApplicationDidBecomeActiveNotification, NSSound};
use objc2_foundation::{
    NSArray, NSBundle, NSError, NSNotification, NSNotificationCenter, NSObject, NSObjectProtocol,
    NSOperationQueue, NSString, NSUserDefaults,
};
use objc2_user_notifications::{
    UNAlertStyle, UNAuthorizationOptions, UNAuthorizationStatus, UNMutableNotificationContent,
    UNNotification, UNNotificationDefaultActionIdentifier, UNNotificationPresentationOptions,
    UNNotificationRequest, UNNotificationResponse, UNNotificationSetting, UNNotificationSettings,
    UNUserNotificationCenter, UNUserNotificationCenterDelegate,
};

use super::{NativeAttentionSoundOutcome as Outcome, Permission, Withdrawal};
use crate::notification_permission::Status;

pub(super) const POLL_INTERVAL: Duration = Duration::from_millis(500);
/// Require two consecutive successful queries missing a banner before treating
/// it as silently dismissed. This protects against a click racing the query
/// where macOS removes the clicked banner from `deliveredNotifications` just
/// before delivering `didReceiveNotificationResponse` on the main run loop.
const MISSED_POLLS_BEFORE_DISMISS: u8 = 2;

fn has_bundle() -> bool {
    NSBundle::mainBundle().bundleIdentifier().is_some()
}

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
    if !has_bundle() {
        return None;
    }
    let (send, received) = futures::channel::mpsc::unbounded();
    let callback = RcBlock::new(move |_: NonNull<NSNotification>| {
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
    if !has_bundle() {
        return 0;
    }
    NSUserDefaults::standardUserDefaults().integerForKey(&NSString::from_str(SUPPRESSION)) as u8
}

pub fn save_suppression(mask: u8) {
    if has_bundle() {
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
    if !has_bundle() {
        return Permission::default();
    }
    let (send, received) = oneshot::channel();
    let send = Mutex::new(Some(send));
    UNUserNotificationCenter::currentNotificationCenter()
        .getNotificationSettingsWithCompletionHandler(&RcBlock::new(
            move |settings: NonNull<UNNotificationSettings>| {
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
    if has_bundle() {
        request(answer);
    }
    async move {
        // Dropped without an answer when there was nobody to ask.
        let _ = answered.await;
        permission().await
    }
}

fn request(answer: oneshot::Sender<()>) {
    let answer = Mutex::new(Some(answer));
    UNUserNotificationCenter::currentNotificationCenter()
        .requestAuthorizationWithOptions_completionHandler(
            UNAuthorizationOptions::Alert
                | UNAuthorizationOptions::Sound
                | UNAuthorizationOptions::Badge,
            &RcBlock::new(move |_: Bool, _: *mut NSError| {
                if let Some(answer) = answer.lock().unwrap().take() {
                    let _ = answer.send(());
                }
            }),
        );
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct QueryError;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum ResponseAction {
    DefaultClick,
    Other,
}

pub(super) trait NotificationCenter: Send + Sync + 'static {
    type Delivered: IntoIterator<Item = String> + Send + 'static;

    fn post(
        &self,
        id: String,
        title: String,
        body: String,
    ) -> impl Future<Output = bool> + Send + 'static;

    fn remove(&self, id: String) -> impl Future<Output = ()> + Send + 'static;

    fn delivered_notifications(
        &self,
    ) -> impl Future<Output = Result<Self::Delivered, QueryError>> + Send + 'static;
}

pub(super) trait WatcherRuntime: Send + Sync + 'static {
    fn spawn(&self, task: impl Future<Output = ()> + Send + 'static);
    fn timer(&self, duration: Duration) -> impl Future<Output = ()> + Send + 'static;
}

static EXECUTOR: OnceLock<gpui_kit::BackgroundExecutor> = OnceLock::new();

pub fn use_executor(executor: gpui_kit::BackgroundExecutor) {
    let _ = EXECUTOR.set(executor);
}

struct MacRuntime;

impl WatcherRuntime for MacRuntime {
    fn spawn(&self, task: impl Future<Output = ()> + Send + 'static) {
        if let Some(executor) = EXECUTOR.get() {
            executor.spawn(task).detach();
        } else {
            std::thread::Builder::new()
                .name("koushi-macos-notifications".into())
                .spawn(move || futures::executor::block_on(task))
                .expect("spawn macos notification watcher thread");
        }
    }

    fn timer(&self, duration: Duration) -> impl Future<Output = ()> + Send + 'static {
        if let Some(executor) = EXECUTOR.get() {
            Either::Left(executor.timer(duration))
        } else {
            Either::Right(FallbackTimer::new(duration))
        }
    }
}

struct FallbackTimerState {
    done: bool,
    canceled: bool,
    waker: Option<Waker>,
}

struct FallbackTimer {
    shared: Arc<(Mutex<FallbackTimerState>, Condvar)>,
}

impl FallbackTimer {
    fn new(duration: Duration) -> Self {
        let shared = Arc::new((
            Mutex::new(FallbackTimerState {
                done: false,
                canceled: false,
                waker: None,
            }),
            Condvar::new(),
        ));
        let worker = shared.clone();
        std::thread::Builder::new()
            .name("koushi-macos-notification-timer".into())
            .spawn(move || {
                let (lock, cv) = &*worker;
                let mut state = lock.lock().unwrap();
                if !state.canceled {
                    let (guard, _) = cv.wait_timeout(state, duration).unwrap();
                    state = guard;
                }
                state.done = true;
                if let Some(waker) = state.waker.take() {
                    drop(state);
                    waker.wake();
                }
            })
            .expect("spawn fallback notification timer");
        Self { shared }
    }
}

impl Future for FallbackTimer {
    type Output = ();

    fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<()> {
        let mut state = self.shared.0.lock().unwrap();
        if state.done {
            Poll::Ready(())
        } else {
            state.waker = Some(cx.waker().clone());
            Poll::Pending
        }
    }
}

impl Drop for FallbackTimer {
    fn drop(&mut self) {
        let mut state = self.shared.0.lock().unwrap();
        state.canceled = true;
        self.shared.1.notify_one();
    }
}

fn default_action_id() -> &'static str {
    static CACHED: OnceLock<String> = OnceLock::new();
    CACHED.get_or_init(|| unsafe { UNNotificationDefaultActionIdentifier.to_string() })
}

define_class!(
    #[unsafe(super(NSObject))]
    #[name = "KoushiUserNotificationDelegate"]
    struct KoushiNotificationDelegate;

    unsafe impl NSObjectProtocol for KoushiNotificationDelegate {}

    unsafe impl UNUserNotificationCenterDelegate for KoushiNotificationDelegate {
        #[unsafe(method(userNotificationCenter:willPresentNotification:withCompletionHandler:))]
        fn will_present_notification(
            &self,
            _center: &UNUserNotificationCenter,
            _notification: &UNNotification,
            completion_handler: &block2::DynBlock<dyn Fn(UNNotificationPresentationOptions)>,
        ) {
            completion_handler.call((UNNotificationPresentationOptions::Banner
                | UNNotificationPresentationOptions::Sound,));
        }

        #[unsafe(method(userNotificationCenter:didReceiveNotificationResponse:withCompletionHandler:))]
        fn did_receive_response(
            &self,
            _center: &UNUserNotificationCenter,
            response: &UNNotificationResponse,
            completion_handler: &block2::DynBlock<dyn Fn()>,
        ) {
            let request_id = response.notification().request().identifier().to_string();
            let action_id = response.actionIdentifier().to_string();
            let action = if action_id == default_action_id() {
                ResponseAction::DefaultClick
            } else {
                ResponseAction::Other
            };
            shared_owner().handle_response(&request_id, action);
            completion_handler.call(());
        }
    }
);

impl KoushiNotificationDelegate {
    fn new() -> Retained<Self> {
        let this = Self::alloc().set_ivars(());
        unsafe { objc2::msg_send![super(this), init] }
    }
}

fn ensure_delegate_installed() {
    static DELEGATE: OnceLock<Retained<KoushiNotificationDelegate>> = OnceLock::new();
    let _ = DELEGATE.get_or_init(|| {
        let delegate = KoushiNotificationDelegate::new();
        let center = UNUserNotificationCenter::currentNotificationCenter();
        center.setDelegate(Some(ProtocolObject::from_ref(&*delegate)));
        delegate
    });
}

struct RealNotificationCenter;

impl NotificationCenter for RealNotificationCenter {
    type Delivered = Vec<String>;

    fn post(
        &self,
        id: String,
        title: String,
        body: String,
    ) -> impl Future<Output = bool> + Send + 'static {
        let received = if has_bundle() {
            ensure_delegate_installed();
            let content = UNMutableNotificationContent::new();
            content.setTitle(&NSString::from_str(&title));
            content.setBody(&NSString::from_str(&body));
            let request = UNNotificationRequest::requestWithIdentifier_content_trigger(
                &NSString::from_str(&id),
                &content,
                None,
            );
            let (send, received) = oneshot::channel();
            let send = Mutex::new(Some(send));
            UNUserNotificationCenter::currentNotificationCenter()
                .addNotificationRequest_withCompletionHandler(
                    &request,
                    Some(&RcBlock::new(move |err: *mut NSError| {
                        if let Some(send) = send.lock().unwrap().take() {
                            let _ = send.send(err.is_null());
                        }
                    })),
                );
            Some(received)
        } else {
            None
        };
        async move {
            match received {
                Some(received) => received.await.unwrap_or(false),
                None => false,
            }
        }
    }

    fn remove(&self, id: String) -> impl Future<Output = ()> + Send + 'static {
        if has_bundle() {
            let ids = NSArray::from_retained_slice(&[NSString::from_str(&id)]);
            let center = UNUserNotificationCenter::currentNotificationCenter();
            center.removePendingNotificationRequestsWithIdentifiers(&ids);
            center.removeDeliveredNotificationsWithIdentifiers(&ids);
        }
        async {}
    }

    fn delivered_notifications(
        &self,
    ) -> impl Future<Output = Result<Self::Delivered, QueryError>> + Send + 'static {
        let received = if has_bundle() {
            let (send, received) = oneshot::channel();
            let send = Mutex::new(Some(send));
            UNUserNotificationCenter::currentNotificationCenter()
                .getDeliveredNotificationsWithCompletionHandler(&RcBlock::new(
                    move |notifications: NonNull<NSArray<UNNotification>>| {
                        let ids: Vec<String> = unsafe { notifications.as_ref() }
                            .iter()
                            .map(|notification| notification.request().identifier().to_string())
                            .collect();
                        if let Some(send) = send.lock().unwrap().take() {
                            let _ = send.send(ids);
                        }
                    },
                ));
            Some(received)
        } else {
            None
        };
        async move {
            match received {
                Some(received) => received.await.map_err(|_| QueryError),
                None => Err(QueryError),
            }
        }
    }
}

struct WaiterEntry {
    /// Monotonic sequence assigned once `addNotificationRequest` succeeds.
    /// `None` while posting is still in flight. A query started at `query_seq`
    /// only evaluates entries with `posted_seq <= Some(query_seq)`.
    posted_seq: Option<u64>,
    /// Consecutive successful queries (started at or after `posted_seq`) where
    /// this ID was absent from the delivered notification set.
    missed_polls: u8,
    sender: oneshot::Sender<bool>,
}

#[derive(Default)]
struct OwnerState {
    next_seq: u64,
    waiters: HashMap<String, WaiterEntry>,
    watcher_running: bool,
    query_in_flight: bool,
    cancel_timer: Option<oneshot::Sender<()>>,
    reconcile_waiter_checks: u64,
}

impl OwnerState {
    fn has_pollable_waiters(&self) -> bool {
        self.waiters
            .values()
            .any(|entry| entry.posted_seq.is_some())
    }

    fn cancel_timer_if_idle(&mut self) {
        if !self.has_pollable_waiters()
            && let Some(cancel) = self.cancel_timer.take()
        {
            let _ = cancel.send(());
        }
    }
}

/// Single macOS notification owner shared across all accounts.
///
/// Clicks are delivered directly by the `UNUserNotificationCenterDelegate`.
/// Silent dismissals of buttonless banners are reconciled by at most one
/// shared timer and at most one in-flight `getDeliveredNotifications` query,
/// building one `HashSet` per tick and stopping as soon as no waiter remains.
pub(super) struct MacNotificationOwner<C, R> {
    center: C,
    runtime: R,
    next_id: AtomicU64,
    state: Mutex<OwnerState>,
}

impl<C: NotificationCenter, R: WatcherRuntime> MacNotificationOwner<C, R> {
    pub(super) fn new(center: C, runtime: R) -> Arc<Self> {
        Arc::new(Self {
            center,
            runtime,
            next_id: AtomicU64::new(0),
            state: Mutex::new(OwnerState::default()),
        })
    }

    pub(super) fn handle_response(&self, id: &str, action: ResponseAction) {
        let removed = {
            let mut state = self.state.lock().unwrap();
            let removed = state.waiters.remove(id);
            state.cancel_timer_if_idle();
            removed
        };
        if let Some(entry) = removed {
            let _ = entry
                .sender
                .send(matches!(action, ResponseAction::DefaultClick));
        }
    }

    #[cfg(test)]
    pub(super) fn active_waiters(&self) -> usize {
        self.state.lock().unwrap().waiters.len()
    }

    #[cfg(test)]
    pub(super) fn reconcile_waiter_checks(&self) -> u64 {
        self.state.lock().unwrap().reconcile_waiter_checks
    }

    fn deregister(&self, id: &str) {
        let mut state = self.state.lock().unwrap();
        state.waiters.remove(id);
        state.cancel_timer_if_idle();
    }

    pub(super) async fn post_at(
        self: &Arc<Self>,
        title: String,
        body: String,
        withdrawn: &mut oneshot::Receiver<Withdrawal>,
    ) -> Option<OwnedBanner<C, R>> {
        if !matches!(withdrawn.try_recv(), Ok(None)) {
            return None;
        }
        let id = format!(
            "koushi-gpui-{}-{}",
            std::process::id(),
            self.next_id.fetch_add(1, Ordering::Relaxed)
        );
        let (tx, rx) = oneshot::channel();
        {
            let mut state = self.state.lock().unwrap();
            state.waiters.insert(
                id.clone(),
                WaiterEntry {
                    posted_seq: None,
                    missed_polls: 0,
                    sender: tx,
                },
            );
        }

        // Release registration if this future is canceled while posting is in flight.
        struct PostGuard<C: NotificationCenter, R: WatcherRuntime> {
            owner: Arc<MacNotificationOwner<C, R>>,
            id: String,
            armed: bool,
        }
        impl<C: NotificationCenter, R: WatcherRuntime> Drop for PostGuard<C, R> {
            fn drop(&mut self) {
                if self.armed {
                    self.owner.deregister(&self.id);
                }
            }
        }
        let mut guard = PostGuard {
            owner: self.clone(),
            id: id.clone(),
            armed: true,
        };

        let posted = self.center.post(id.clone(), title, body).await;
        if !posted {
            return None;
        }

        match withdrawn.try_recv() {
            Ok(None) => {}
            Ok(Some(Withdrawal::Close)) => {
                guard.armed = false;
                self.deregister(&id);
                self.center.remove(id).await;
                return None;
            }
            _ => {
                return None;
            }
        }

        guard.armed = false;
        let should_spawn = {
            let mut state = self.state.lock().unwrap();
            if state.waiters.contains_key(&id) {
                state.next_seq += 1;
                let seq = state.next_seq;
                if let Some(entry) = state.waiters.get_mut(&id) {
                    entry.posted_seq = Some(seq);
                }
                if !state.watcher_running {
                    state.watcher_running = true;
                    true
                } else {
                    false
                }
            } else {
                // Already resolved by an immediate delegate response before post returned.
                false
            }
        };
        if should_spawn {
            self.runtime.spawn(run_watcher(self.clone()));
        }

        Some(OwnedBanner {
            owner: self.clone(),
            id,
            rx: Some(rx),
            active: AtomicBool::new(true),
        })
    }

    pub(super) async fn remove(&self, id: &str) {
        self.deregister(id);
        self.center.remove(id.to_owned()).await;
    }
}

async fn run_watcher<C: NotificationCenter, R: WatcherRuntime>(
    owner: Arc<MacNotificationOwner<C, R>>,
) {
    loop {
        let cancel_rx = {
            let mut state = owner.state.lock().unwrap();
            if !state.has_pollable_waiters() {
                state.watcher_running = false;
                state.cancel_timer = None;
                return;
            }
            let (tx, rx) = oneshot::channel();
            state.cancel_timer = Some(tx);
            rx
        };

        let timer = owner.runtime.timer(POLL_INTERVAL);
        let canceled = matches!(
            futures::future::select(cancel_rx, std::pin::pin!(timer)).await,
            Either::Left(_)
        );
        if canceled {
            let mut state = owner.state.lock().unwrap();
            state.cancel_timer = None;
            if !state.has_pollable_waiters() {
                state.watcher_running = false;
                return;
            }
            continue;
        }

        let query_seq = {
            let mut state = owner.state.lock().unwrap();
            state.cancel_timer = None;
            if !state.has_pollable_waiters() {
                state.watcher_running = false;
                return;
            }
            debug_assert!(!state.query_in_flight);
            state.query_in_flight = true;
            state.next_seq += 1;
            state.next_seq
        };

        let result = owner.center.delivered_notifications().await;
        // Build one set of delivered IDs outside the lock: O(D) enumeration work.
        let delivered: Option<HashSet<String>> = result.ok().map(|list| list.into_iter().collect());

        let (dismissed, should_stop) = {
            let mut state = owner.state.lock().unwrap();
            state.query_in_flight = false;

            let mut dismissed = Vec::new();
            if let Some(delivered) = delivered {
                let mut to_dismiss = Vec::new();
                let mut checks = 0u64;
                for (id, entry) in &mut state.waiters {
                    let Some(posted_seq) = entry.posted_seq else {
                        continue;
                    };
                    if posted_seq > query_seq {
                        continue;
                    }
                    checks += 1;
                    if delivered.contains(id) {
                        entry.missed_polls = 0;
                    } else {
                        entry.missed_polls = entry.missed_polls.saturating_add(1);
                        if entry.missed_polls >= MISSED_POLLS_BEFORE_DISMISS {
                            to_dismiss.push(id.clone());
                        }
                    }
                }
                state.reconcile_waiter_checks += checks;
                for id in to_dismiss {
                    if let Some(entry) = state.waiters.remove(&id) {
                        dismissed.push(entry.sender);
                    }
                }
            }

            let should_stop = !state.has_pollable_waiters();
            if should_stop {
                state.watcher_running = false;
            }
            (dismissed, should_stop)
        };

        for sender in dismissed {
            let _ = sender.send(false);
        }
        if should_stop {
            return;
        }
    }
}

pub(super) struct OwnedBanner<C: NotificationCenter, R: WatcherRuntime> {
    owner: Arc<MacNotificationOwner<C, R>>,
    id: String,
    rx: Option<oneshot::Receiver<bool>>,
    active: AtomicBool,
}

impl<C: NotificationCenter, R: WatcherRuntime> OwnedBanner<C, R> {
    pub(super) fn id(&self) -> String {
        self.id.clone()
    }

    pub(super) async fn clicked(mut self) -> bool {
        let Some(rx) = self.rx.take() else {
            return false;
        };
        let clicked = rx.await.unwrap_or(false);
        self.active.store(false, Ordering::Relaxed);
        self.owner.deregister(&self.id);
        clicked
    }
}

impl<C: NotificationCenter, R: WatcherRuntime> Drop for OwnedBanner<C, R> {
    fn drop(&mut self) {
        if self.active.swap(false, Ordering::Relaxed) {
            self.owner.deregister(&self.id);
        }
    }
}

fn shared_owner() -> &'static Arc<MacNotificationOwner<RealNotificationCenter, MacRuntime>> {
    static OWNER: OnceLock<Arc<MacNotificationOwner<RealNotificationCenter, MacRuntime>>> =
        OnceLock::new();
    OWNER.get_or_init(|| MacNotificationOwner::new(RealNotificationCenter, MacRuntime))
}

pub struct Banner(OwnedBanner<RealNotificationCenter, MacRuntime>);

impl super::Banner for Banner {
    type Id = String;

    async fn post(title: String, body: String) -> Option<Self> {
        let (_, mut withdrawn) = oneshot::channel();
        shared_owner()
            .post_at(title, body, &mut withdrawn)
            .await
            .map(Self)
    }

    async fn post_at(
        _place: &super::Place,
        payload: super::NativeNotificationPayload,
        withdrawn: &mut oneshot::Receiver<Withdrawal>,
    ) -> Option<Self> {
        shared_owner()
            .post_at(payload.title, payload.body, withdrawn)
            .await
            .map(Self)
    }

    fn id(&self) -> String {
        self.0.id()
    }

    async fn clicked(self) -> bool {
        self.0.clicked().await
    }

    async fn remove(id: &String) {
        shared_owner().remove(id).await;
    }
}
