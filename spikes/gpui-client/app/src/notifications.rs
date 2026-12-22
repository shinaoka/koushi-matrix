//! Desktop attention: the Dock badge, a sound and a banner when Core raises
//! an alert. Core decides what deserves attention and what the banner says
//! (including whether it may show message text); this module only tells Core
//! whether the window has focus, delivers what Core produced, reports the
//! outcome of a sound, and opens the room when a banner is clicked.
//!
//! macOS: the Dock badge and the sound work for any binary. Banners go through
//! the legacy user-notification centre, which does not need a bundle but is
//! attributed to a stand-in application; they were not checked in this
//! environment. Other platforms deliver nothing and say so through Core's
//! `Unsupported` outcome.

use std::sync::atomic::{AtomicU64, Ordering};

use gpui_kit::*;
use koushi_gpui_bridge::{
    protocol::{AppCommand, CoreCommand, CoreEvent, NativeAttentionEvent},
    state::{
        AppState, NativeAttentionCapability, NativeAttentionDispatchId,
        NativeAttentionSoundOutcome, NativeNotificationPayload,
    },
};

use crate::store::{Store, StoreEvent};

/// The Dock badge a state asks for: Core's count, when badges are on and the
/// platform has one.
pub(crate) fn badge_count(state: &AppState) -> u64 {
    let summary = &state.native_attention.summary;
    if !state.settings.values.notifications.badges
        || summary.capabilities.badge == NativeAttentionCapability::Unavailable
    {
        return 0;
    }
    summary.badge_count
}

/// The banner to show for a state, if its alert is new: `seen` is the alert
/// identity already handled.
pub(crate) fn fresh_banner(
    state: &AppState,
    seen: Option<u64>,
) -> Option<(u64, NativeNotificationPayload)> {
    let alert = state.native_attention.summary.alert_id?;
    if Some(alert) == seen || !state.settings.values.notifications.desktop_notifications {
        return None;
    }
    state
        .native_attention
        .notification
        .clone()
        .map(|payload| (alert, payload))
}

/// `Some(alert)` when a new alert should also make a sound.
pub(crate) fn fresh_sound(state: &AppState, seen: Option<u64>) -> Option<u64> {
    let alert = state.native_attention.summary.alert_id?;
    let notifications = &state.settings.values.notifications;
    (Some(alert) != seen
        && notifications.sound
        && state.native_attention.summary.candidate.is_some()
        && state.native_attention.summary.capabilities.sound
            != NativeAttentionCapability::Unavailable)
        .then_some(alert)
}

/// Keeps the watcher alive for as long as the app runs.
struct Handle(#[allow(dead_code)] Entity<Attention>);
impl Global for Handle {}

struct Attention {
    store: Entity<Store>,
    focus_generation: u64,
    last_badge: Option<u64>,
    banner_alert: Option<u64>,
    sound_alert: Option<u64>,
    /// The sound dispatch Core has not admitted yet.
    dispatching: Option<NativeAttentionDispatchId>,
    _subscriptions: Vec<Subscription>,
}

/// Starts delivering Core's attention to this window. Call once with the main
/// window, after the store exists.
pub fn init(store: Entity<Store>, window: &mut Window, cx: &mut App) {
    let attention = cx.new(|cx| {
        let observe = cx.observe_in(&store, window, |this: &mut Attention, _, window, cx| {
            this.state_changed(window, cx)
        });
        let events = cx.subscribe_in(
            &store,
            window,
            |this: &mut Attention, _, event: &StoreEvent, window, cx| {
                if let StoreEvent::Core(CoreEvent::NativeAttention(
                    NativeAttentionEvent::DispatchAdmission {
                        dispatch_id,
                        accepted,
                    },
                )) = event
                {
                    this.admitted(*dispatch_id, *accepted, window, cx);
                }
            },
        );
        let focus = cx.observe_window_activation(window, |this: &mut Attention, window, cx| {
            this.report_focus(window.is_window_active(), cx)
        });
        Attention {
            store: store.clone(),
            focus_generation: 0,
            last_badge: None,
            banner_alert: None,
            sound_alert: None,
            dispatching: None,
            _subscriptions: vec![observe, events, focus],
        }
    });
    attention.update(cx, |this, cx| {
        this.report_focus(window.is_window_active(), cx);
        this.state_changed(window, cx);
    });
    cx.set_global(Handle(attention));
}

static BLOCKING_BANNERS: AtomicU64 = AtomicU64::new(0);

impl Attention {
    fn report_focus(&mut self, focused: bool, cx: &mut Context<Self>) {
        self.focus_generation += 1;
        let observation_generation = self.focus_generation;
        self.store.update(cx, |store, _| {
            store.bridge().send(|request_id| {
                CoreCommand::App(AppCommand::ObserveNativeWindowFocus {
                    request_id,
                    focused,
                    observation_generation,
                })
            });
        });
    }

    fn state_changed(&mut self, _window: &mut Window, cx: &mut Context<Self>) {
        let state = self.store.read(cx).state().clone();
        let badge = badge_count(&state);
        if self.last_badge != Some(badge) {
            self.last_badge = Some(badge);
            platform::set_badge(badge);
        }
        if let Some(alert) = fresh_sound(&state, self.sound_alert) {
            self.sound_alert = Some(alert);
            self.start_sound(cx);
        }
        if let Some((alert, payload)) = fresh_banner(&state, self.banner_alert) {
            self.banner_alert = Some(alert);
            self.show_banner(payload, cx);
        }
    }

    fn start_sound(&mut self, cx: &mut Context<Self>) {
        let mut minted = None;
        self.store.update(cx, |store, _| {
            store.bridge().send(|request_id| {
                let id =
                    NativeAttentionDispatchId::new(request_id.connection_id.0, request_id.sequence);
                minted = Some(id);
                CoreCommand::App(AppCommand::StartNativeAttentionDispatch {
                    request_id,
                    dispatch_id: id,
                })
            });
        });
        self.dispatching = minted;
    }

    /// Core admitted (or refused) the sound it was asked about. The outcome
    /// reported back is what the player really did.
    fn admitted(
        &mut self,
        id: NativeAttentionDispatchId,
        accepted: bool,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.dispatching != Some(id) {
            return;
        }
        self.dispatching = None;
        if !accepted {
            return;
        }
        let (done, result) = futures::channel::oneshot::channel();
        std::thread::spawn(move || {
            let _ = done.send(platform::play_sound());
        });
        cx.spawn(async move |this, cx| {
            let outcome = result.await.unwrap_or(NativeAttentionSoundOutcome::Failed);
            this.update(cx, |this, cx| {
                this.store.update(cx, |store, _| {
                    store.bridge().send(|request_id| {
                        CoreCommand::App(AppCommand::SettleNativeAttentionDispatch {
                            request_id,
                            dispatch_id: id,
                            outcome,
                        })
                    });
                });
            })
            .ok();
        })
        .detach();
    }

    fn show_banner(&mut self, payload: NativeNotificationPayload, cx: &mut Context<Self>) {
        if BLOCKING_BANNERS.load(Ordering::Relaxed) >= 4 {
            return;
        }
        let room_id = payload.target.room_id.clone();
        let (clicked, waiting) = futures::channel::oneshot::channel::<()>();
        BLOCKING_BANNERS.fetch_add(1, Ordering::Relaxed);
        platform::banner(payload.title, payload.body, move |was_clicked| {
            BLOCKING_BANNERS.fetch_sub(1, Ordering::Relaxed);
            if was_clicked {
                let _ = clicked.send(());
            }
        });
        cx.spawn(async move |this, cx| {
            if waiting.await.is_ok() {
                this.update(cx, |this, cx| {
                    this.store.read(cx).bridge().select_room(room_id);
                    cx.activate(true);
                })
                .ok();
            }
        })
        .detach();
    }
}

#[cfg(target_os = "macos")]
mod platform {
    /// Sets the Dock tile's badge; 0 clears it. Runs on the main thread, as
    /// GPUI's foreground does.
    pub fn set_badge(count: u64) {
        use objc2_foundation::NSString;
        let Some(marker) = objc2::MainThreadMarker::new() else {
            return;
        };
        let tile = objc2_app_kit::NSApplication::sharedApplication(marker).dockTile();
        let label = (count > 0).then(|| NSString::from_str(&count.to_string()));
        tile.setBadgeLabel(label.as_deref());
    }

    /// Plays a system sound and reports whether it did: `Unsupported` when the
    /// player is missing, `Failed` when it exited with an error.
    pub fn play_sound() -> super::NativeAttentionSoundOutcome {
        use super::NativeAttentionSoundOutcome as Outcome;
        match std::process::Command::new("/usr/bin/afplay")
            .arg("/System/Library/Sounds/Glass.aiff")
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status()
        {
            Ok(status) if status.success() => Outcome::Played,
            Ok(_) => Outcome::Failed,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Outcome::Unsupported,
            Err(_) => Outcome::Failed,
        }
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
}

#[cfg(test)]
mod tests {
    use super::*;

    #[core::prelude::v1::test]
    fn no_badge_without_the_setting_or_the_platform() {
        let mut state = AppState::default();
        state.native_attention.summary.badge_count = 5;
        state.settings.values.notifications.badges = true;
        state.native_attention.summary.capabilities.badge = NativeAttentionCapability::Available;
        assert_eq!(badge_count(&state), 5);
        state.settings.values.notifications.badges = false;
        assert_eq!(badge_count(&state), 0);
        state.settings.values.notifications.badges = true;
        state.native_attention.summary.capabilities.badge = NativeAttentionCapability::Unavailable;
        assert_eq!(badge_count(&state), 0);
    }

    #[core::prelude::v1::test]
    fn an_alert_is_delivered_once() {
        let mut state = AppState::default();
        state.native_attention.summary.alert_id = Some(3);
        assert!(fresh_banner(&state, None).is_none()); // no payload from Core
        assert_eq!(fresh_sound(&state, Some(3)), None);
    }
}
