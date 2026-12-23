//! What a message that could not be decrypted says about getting its keys:
//! where Core's own recovery stands, what the reader can do, and the request
//! for the keys of past messages.

use gpui_kit::{component::ActiveTheme as _, *};
use koushi_gpui_bridge::{
    protocol::{CoreCommand, RoomCommand},
    state::{HistoryKeyRecoveryFailure, HistoryKeyRecoveryState, HistoryKeyRecoveryStatus},
};

use super::{Env, controls};
use crate::i18n::t;

/// The text for a recovery stage Core publishes; `None` for one it does not
/// word (the stage is a closed token, so a new one stays silent).
pub(super) fn stage_id(stage: &str) -> Option<&'static str> {
    Some(match stage {
        "checking_local" => "timeline.recoveryCheckingLocal",
        "checking_backup" => "timeline.recoveryCheckingBackup",
        "requesting_own_devices" => "timeline.recoveryRequestingDevices",
        "repairing_olm" => "timeline.recoveryRepairingOlm",
        "waiting_for_key" => "timeline.recoveryWaitingForKey",
        "key_received" | "retrying_decryption" => "timeline.recoveryRetrying",
        "recovered" => "timeline.recoveryRecovered",
        "temporarily_failed" => "timeline.recoveryTemporarilyFailed",
        "automatic_paths_exhausted" => "timeline.recoveryExhausted",
        "unrecoverable_no_known_holder" => "timeline.recoveryUnrecoverable",
        _ => return None,
    })
}

/// The text for what the reader can still do once automatic recovery is over.
pub(super) fn guidance_id(guidance: &str) -> Option<&'static str> {
    Some(match guidance {
        "another_own_device" => "timeline.recoveryGuidanceAnotherDevice",
        "backup_unavailable" => "timeline.recoveryGuidanceBackup",
        "sender_reshare_may_recover" => "timeline.recoveryGuidanceSenderMessage",
        "ask_sender_to_repost" => "timeline.recoveryGuidanceRepost",
        _ => return None,
    })
}

fn failure_id(reason: HistoryKeyRecoveryFailure) -> &'static str {
    match reason {
        HistoryKeyRecoveryFailure::VerificationRequired => "historyKeys.verify",
        HistoryKeyRecoveryFailure::Network => "historyKeys.network",
        HistoryKeyRecoveryFailure::MembershipChanged => "historyKeys.membership",
        HistoryKeyRecoveryFailure::HistoryNotShared => "historyKeys.visibility",
        HistoryKeyRecoveryFailure::TooLarge => "historyKeys.limit",
        HistoryKeyRecoveryFailure::NoRecipients => "historyKeys.noRecipients",
        HistoryKeyRecoveryFailure::RateLimited => "historyKeys.rateLimit",
        HistoryKeyRecoveryFailure::Storage => "historyKeys.storage",
        HistoryKeyRecoveryFailure::InvalidResponse => "historyKeys.invalid",
    }
}

fn hint(text: SharedString, error: bool, cx: &App) -> Div {
    let theme = cx.theme();
    div()
        .text_size(px(12.))
        .text_color(if error {
            theme.danger
        } else {
            theme.muted_foreground
        })
        .child(text)
}

/// A line of the stage text, when Core publishes one.
pub(super) fn stage_line(stage: Option<&str>, cx: &App) -> Option<Div> {
    stage.and_then(stage_id).map(|id| hint(t(id), false, cx))
}

/// A line of guidance, when Core publishes one.
pub(super) fn guidance_line(guidance: Option<&str>, cx: &App) -> Option<Div> {
    guidance
        .and_then(guidance_id)
        .map(|id| hint(t(id), true, cx))
}

/// "Request decryption keys for past messages", its outcome and what it does.
pub(super) fn history_keys(
    id: &str,
    state: Option<&HistoryKeyRecoveryState>,
    env: &Env,
    cx: &App,
) -> Div {
    let status = state.map(|state| &state.status);
    let sending = matches!(status, Some(HistoryKeyRecoveryStatus::Sending));
    let requested = matches!(
        status,
        Some(HistoryKeyRecoveryStatus::Requested { .. } | HistoryKeyRecoveryStatus::Partial { .. })
    );
    let failure = match status {
        Some(
            HistoryKeyRecoveryStatus::Failed { reason }
            | HistoryKeyRecoveryStatus::Partial { reason, .. },
        ) => Some(*reason),
        _ => None,
    };
    let label = t(if sending {
        "historyKeys.sending"
    } else if requested {
        "historyKeys.retry"
    } else {
        "historyKeys.request"
    });
    let button = controls::action(format!("{id}:history-keys"), "key-round", label, false, cx)
        .debug_selector(|| "history-keys".to_owned());
    let env = env.clone();
    let button = if sending {
        // The request is going out; a second click would only repeat it.
        div().opacity(0.6).child(button).into_any_element()
    } else {
        button
            .on_click(move |_, _, cx| request(&env, cx))
            .into_any_element()
    };
    div()
        .flex()
        .flex_col()
        .items_start()
        .gap_1()
        .children(requested.then(|| hint(t("historyKeys.requested"), false, cx)))
        .child(div().mt(px(6.)).child(button))
        .children(failure.map(|reason| hint(t(failure_id(reason)), true, cx)))
        .child(hint(t("historyKeys.explanation"), false, cx))
}

fn request(env: &Env, cx: &mut App) {
    let room_id = env.room_id();
    env.store.update(cx, |store, _| {
        let id = store.bridge().send(|request_id| {
            CoreCommand::Room(RoomCommand::RequestHistoryKeys {
                request_id,
                room_id,
                force_all: false,
            })
        });
        store.watch(id, "request the keys of past messages");
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[core::prelude::v1::test]
    fn every_stage_and_guidance_core_words_has_a_text() {
        for stage in [
            "checking_local",
            "checking_backup",
            "requesting_own_devices",
            "repairing_olm",
            "waiting_for_key",
            "key_received",
            "retrying_decryption",
            "recovered",
            "temporarily_failed",
            "automatic_paths_exhausted",
            "unrecoverable_no_known_holder",
        ] {
            let id = stage_id(stage).expect(stage);
            assert_ne!(t(id).as_ref(), id, "{stage}");
        }
        assert_eq!(stage_id("something_new"), None);
        for guidance in [
            "another_own_device",
            "backup_unavailable",
            "sender_reshare_may_recover",
            "ask_sender_to_repost",
        ] {
            let id = guidance_id(guidance).expect(guidance);
            assert_ne!(t(id).as_ref(), id, "{guidance}");
        }
        assert_eq!(guidance_id("something_new"), None);
    }
}
