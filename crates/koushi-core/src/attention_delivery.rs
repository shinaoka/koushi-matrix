//! What a desktop shell delivers when an account raises an alert: the banner,
//! the sound, and taking old banners away.
//!
//! The reducer decides what deserves attention (`koushi_state`,
//! `native_attention`). This module turns an account's states into deliveries,
//! each alert once, so that every shell notifies alike. A shell only draws the
//! banner and plays the sound.

use std::{
    collections::HashMap,
    future::Future,
    time::{Duration, Instant},
};

use koushi_protocol::{AppCommand, CoreCommand, CoreEvent, NativeAttentionEvent};
use koushi_state::{
    AppState, DisplayPlatform, NativeAttentionCapability, NativeAttentionDispatchId,
    NativeAttentionSoundOutcome, NativeNotificationPayload, SessionState,
    native_attention_capabilities_for_platform,
};

use crate::{CoreConnection, account_runtime_manager::AccountTabId, executor};

/// After a sound, alerts stay silent for this long.
const SOUND_COOLDOWN: Duration = Duration::from_secs(3);
const ADMISSION_TIMEOUT: Duration = Duration::from_secs(2);

/// The banner the live state admits, or the reason there is none.
pub fn deliverable_notification(
    state: &AppState,
) -> Result<&NativeNotificationPayload, &'static str> {
    let SessionState::Ready(info) = &state.session else {
        return Err("session_unavailable");
    };
    if state.is_agent_account() {
        return Err("agent_account");
    }
    if !state.settings.values.notifications.desktop_notifications {
        return Err("desktop_notifications_off");
    }
    let Some(payload) = &state.native_attention.notification else {
        return Err("no_candidate");
    };
    if info.user_id.is_empty() {
        return Err("session_unavailable");
    }
    Ok(payload)
}

/// What to do about one state of one account.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct AttentionDelivery {
    pub banner: Option<NativeNotificationPayload>,
    pub sound: bool,
    /// The account has nothing left to announce: its banners go away.
    pub clear: bool,
}

/// Remembers, over all accounts, which alerts were delivered.
pub struct AttentionTracker {
    /// Whether this platform can play a sound. An account's own state does not
    /// know the platform.
    can_sound: bool,
    /// The last alert of each account, and whether its banners were cleared.
    accounts: HashMap<AccountTabId, (Option<u64>, bool)>,
    last_sound: Option<Instant>,
}

impl AttentionTracker {
    pub fn new(platform: DisplayPlatform) -> Self {
        let capabilities = native_attention_capabilities_for_platform(platform);
        Self {
            can_sound: capabilities.sound == NativeAttentionCapability::Available,
            accounts: HashMap::new(),
            last_sound: None,
        }
    }

    /// A shell can supply a player even when the platform baseline has none.
    /// Playback still requires admission and reports the actual backend outcome.
    #[must_use]
    pub fn with_sound_backend(mut self) -> Self {
        self.can_sound = true;
        self
    }

    pub fn observe(
        &mut self,
        tab: &AccountTabId,
        state: &AppState,
        now: Instant,
    ) -> AttentionDelivery {
        let summary = &state.native_attention.summary;
        let notifications = &state.settings.values.notifications;
        let ready = matches!(state.session, SessionState::Ready(_));
        let (seen, cleared) = self.accounts.entry(tab.clone()).or_insert((None, true));

        let quiet = !ready || !notifications.desktop_notifications || summary.unread_count == 0;
        let clear = quiet && !*cleared;
        *cleared = quiet;

        // The alert's identity alone tells a new one: its texts and counts
        // move while it stands (#1802).
        let fresh = ready && summary.alert_id.is_some() && summary.alert_id != *seen;
        if ready {
            *seen = summary.alert_id;
        } else {
            *seen = None;
        }
        if !fresh || summary.candidate.is_none() {
            return AttentionDelivery {
                clear,
                ..Default::default()
            };
        }
        let cooling = self
            .last_sound
            .is_some_and(|at| now.duration_since(at) < SOUND_COOLDOWN);
        AttentionDelivery {
            banner: deliverable_notification(state).ok().cloned(),
            sound: notifications.sound && self.can_sound && !cooling,
            clear,
        }
    }

    pub fn sound_played(&mut self, now: Instant) {
        self.last_sound = Some(now);
    }

    /// The account's tab is gone.
    pub fn forget(&mut self, tab: &AccountTabId) {
        self.accounts.remove(tab);
    }
}

/// Plays one alert sound with Core's admission, and reports what the player
/// really did. `connection` must receive events. `lock` keeps two sounds from
/// overlapping; the second is skipped.
pub async fn dispatch_attention_sound<F>(
    mut connection: CoreConnection,
    play: impl FnOnce() -> F,
    lock: &tokio::sync::Mutex<()>,
) -> (
    NativeAttentionSoundOutcome,
    Option<NativeAttentionDispatchId>,
)
where
    F: Future<Output = NativeAttentionSoundOutcome>,
{
    let Ok(_guard) = lock.try_lock() else {
        return (NativeAttentionSoundOutcome::Skipped, None);
    };
    let request_id = connection.next_request_id();
    let dispatch_id =
        NativeAttentionDispatchId::new(request_id.connection_id.0, request_id.sequence);
    let start = CoreCommand::App(AppCommand::StartNativeAttentionDispatch {
        request_id,
        dispatch_id,
    });
    if connection.command(start).await.is_err() {
        return (NativeAttentionSoundOutcome::Failed, None);
    }
    let admitted = executor::timeout(ADMISSION_TIMEOUT, async {
        loop {
            if let CoreEvent::NativeAttention(NativeAttentionEvent::DispatchAdmission {
                dispatch_id: observed,
                accepted,
            }) = connection.recv_event().await.ok()?
                && observed == dispatch_id
            {
                return Some(accepted);
            }
        }
    })
    .await
    .ok()
    .flatten()
    .unwrap_or(false);
    if !admitted {
        return (NativeAttentionSoundOutcome::Skipped, Some(dispatch_id));
    }
    let outcome = play().await;
    let request_id = connection.next_request_id();
    let settle = CoreCommand::App(AppCommand::SettleNativeAttentionDispatch {
        request_id,
        dispatch_id,
        outcome,
    });
    let _ = connection.command(settle).await;
    (outcome, Some(dispatch_id))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn alerting(alert: u64) -> AppState {
        let mut state = AppState {
            session: SessionState::Ready(koushi_state::SessionInfo {
                homeserver: "https://example.invalid".to_owned(),
                user_id: "@member-1:example.invalid".to_owned(),
                device_id: "DEVICE".to_owned(),
                authentication_method: koushi_state::SessionAuthenticationMethod::Unknown,
            }),
            ..AppState::default()
        };
        state.settings.values.notifications.desktop_notifications = true;
        state.settings.values.notifications.sound = true;
        let summary = &mut state.native_attention.summary;
        summary.unread_count = 1;
        summary.alert_id = Some(alert);
        summary.candidate = Some(candidate());
        state
    }

    fn candidate() -> koushi_state::NativeAttentionCandidate {
        koushi_state::NativeAttentionCandidate {
            room_display_name: "Room".to_owned(),
            kind: koushi_state::RoomAttentionKind::Message,
            unread_count: 1,
            highlight_count: 0,
        }
    }

    #[test]
    fn linux_native_sound_respects_the_account_switch_and_cooldown() {
        let tab = AccountTabId::from_string("1".into());
        let mut baseline = AttentionTracker::new(DisplayPlatform::Linux);
        assert!(!baseline.observe(&tab, &alerting(1), Instant::now()).sound);
        let mut tracker = AttentionTracker::new(DisplayPlatform::Linux).with_sound_backend();
        let now = Instant::now();
        let mut silent = alerting(1);
        silent.settings.values.notifications.sound = false;
        assert!(!tracker.observe(&tab, &silent, now).sound);
        assert!(tracker.observe(&tab, &alerting(2), now).sound);
        tracker.sound_played(now);
        assert!(!tracker.observe(&tab, &alerting(3), now).sound);
    }

    #[test]
    fn an_alert_sounds_once_in_each_account() {
        let (one, two) = (
            AccountTabId::from_string("1".into()),
            AccountTabId::from_string("2".into()),
        );
        let mut tracker = AttentionTracker::new(DisplayPlatform::Macos);
        let now = Instant::now();
        assert!(tracker.observe(&one, &alerting(1), now).sound);
        let mut more = alerting(1);
        more.native_attention.summary.unread_count = 2;
        assert!(!tracker.observe(&one, &more, now).sound);
        assert!(tracker.observe(&two, &alerting(1), now).sound);
        assert!(tracker.observe(&one, &alerting(2), now).sound);
    }

    #[test]
    fn a_burst_of_alerts_sounds_once() {
        let tab = AccountTabId::from_string("1".into());
        let mut tracker = AttentionTracker::new(DisplayPlatform::Macos);
        let now = Instant::now();
        assert!(tracker.observe(&tab, &alerting(1), now).sound);
        tracker.sound_played(now);
        assert!(
            !tracker
                .observe(&tab, &alerting(2), now + Duration::from_secs(1))
                .sound
        );
        assert!(
            tracker
                .observe(&tab, &alerting(3), now + Duration::from_secs(4))
                .sound
        );
    }

    #[test]
    fn banners_go_once_everything_is_read_or_the_session_ends() {
        let tab = AccountTabId::from_string("1".into());
        let mut tracker = AttentionTracker::new(DisplayPlatform::Macos);
        let now = Instant::now();
        assert!(!tracker.observe(&tab, &alerting(1), now).clear);
        let mut read = alerting(1);
        read.native_attention.summary.unread_count = 0;
        assert!(tracker.observe(&tab, &read, now).clear);
        assert!(!tracker.observe(&tab, &read, now).clear);
        assert!(!tracker.observe(&tab, &alerting(2), now).clear);
        let mut out = alerting(2);
        out.session = SessionState::SignedOut;
        let delivery = tracker.observe(&tab, &out, now);
        assert!(delivery.clear && !delivery.sound && delivery.banner.is_none());
    }
}
