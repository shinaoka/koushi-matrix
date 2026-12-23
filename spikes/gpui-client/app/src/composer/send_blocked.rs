//! What the composer offers beside "sending is unavailable until Secure Backup
//! is ready": look again, or open the page that shows the same gate. Core owns
//! admission; these only ask it to look again.

use gpui_kit::{
    component::{
        Disableable as _, Sizable as _,
        button::{Button, ButtonVariants as _},
        h_flex,
    },
    prelude::FluentBuilder as _,
    *,
};
use koushi_gpui_bridge::state::{
    SecureBackupFailureDetail, SecureBackupGateFailureKind, SecureBackupGateState,
};

use crate::i18n::t;

/// The failure the gate recorded, if any.
fn failure(gate: &SecureBackupGateState) -> Option<SecureBackupGateFailureKind> {
    match gate {
        SecureBackupGateState::ExistingBackupNeedsRecovery { failure } => *failure,
        SecureBackupGateState::DegradedRetrying { failure, .. }
        | SecureBackupGateState::BlockedFailed { failure, .. } => Some(*failure),
        _ => None,
    }
}

fn detail(gate: &SecureBackupGateState) -> Option<&SecureBackupFailureDetail> {
    match gate {
        SecureBackupGateState::DegradedRetrying { detail, .. }
        | SecureBackupGateState::BlockedFailed { detail, .. } => detail.as_ref(),
        _ => None,
    }
}

/// Whether asking Core to look again can change the answer: a gate with no
/// recorded failure is still checking, and a failure is worth another look only
/// when Core calls it retryable.
pub fn recheck_can_help(gate: &SecureBackupGateState) -> bool {
    match (failure(gate), detail(gate)) {
        (None, _) => true,
        (Some(_), Some(detail)) => detail.retryable,
        (Some(kind), None) => matches!(
            kind,
            SecureBackupGateFailureKind::Network
                | SecureBackupGateFailureKind::RateLimited
                | SecureBackupGateFailureKind::Timeout
        ),
    }
}

/// The two actions. `retrying` disables the first while a look is running.
pub fn actions(
    can_recheck: bool,
    retrying: bool,
    recheck: impl Fn(&mut Window, &mut App) + 'static,
    settings: impl Fn(&mut Window, &mut App) + 'static,
) -> Div {
    h_flex()
        .gap_2()
        .flex_wrap()
        .when(can_recheck, |row| {
            row.child(
                Button::new("send-blocked-recheck")
                    .outline()
                    .small()
                    .label(t("composer.sendBlockedSecureBackupRecheck"))
                    .disabled(retrying)
                    .on_click(move |_, window, cx| recheck(window, cx)),
            )
        })
        .child(
            Button::new("send-blocked-settings")
                .ghost()
                .small()
                .label(t("composer.sendBlockedSecureBackupSettings"))
                .on_click(move |_, window, cx| settings(window, cx)),
        )
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::prelude::v1::test;

    #[test]
    fn a_gate_still_checking_can_be_rechecked() {
        assert!(recheck_can_help(&SecureBackupGateState::Checking));
    }

    #[test]
    fn a_failure_without_detail_is_retried_only_when_transient() {
        let existing = |failure| SecureBackupGateState::ExistingBackupNeedsRecovery {
            failure: Some(failure),
        };
        assert!(recheck_can_help(&existing(
            SecureBackupGateFailureKind::Network
        )));
        assert!(!recheck_can_help(&existing(
            SecureBackupGateFailureKind::InvalidRecoveryKey
        )));
    }
}
