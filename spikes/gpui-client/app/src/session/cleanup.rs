//! The way out of a sign-in that cannot be verified: take this new device off
//! the account on the server, then erase what this computer kept of it. Core
//! runs it and says which step it is on; this shows that step and sends the
//! user's answers. It never decides what is allowed: a step that Core does not
//! offer right now sends nothing, so a stale click does no harm.
//!
//! Giving up on the proof by resetting the identity is `lost_key`; this is
//! leaving the account.

use super::*;
use crate::settings::ui::confirm;
use koushi_gpui_bridge::state::DeviceCleanupState;

/// Whether Core takes `StartDeviceCleanup` now: the first offer, or a retry.
fn can_start(state: &DeviceCleanupState) -> bool {
    matches!(
        state,
        DeviceCleanupState::Offered { .. }
            | DeviceCleanupState::RemoteFailed { .. }
            | DeviceCleanupState::LocalResetFailed { .. }
    )
}

/// Erasing without having removed the device is only for a removal that
/// failed.
fn can_erase_anyway(state: &DeviceCleanupState) -> bool {
    matches!(state, DeviceCleanupState::RemoteFailed { .. })
}

/// The gate is where this is offered, while the device is not yet trusted.
fn owns_surface(session: &SessionState) -> bool {
    matches!(
        session,
        SessionState::AwaitingVerification { .. } | SessionState::Provisional { .. }
    )
}

/// What the password step may send: the flow, only while Core waits for it.
pub(super) fn password_flow(state: &DeviceCleanupState) -> Option<u64> {
    match state {
        DeviceCleanupState::AwaitingUia { flow_id, .. } => Some(*flow_id),
        _ => None,
    }
}

impl SessionView {
    fn send_cleanup(
        &mut self,
        cx: &mut Context<Self>,
        build: impl FnOnce(RequestId) -> AccountCommand,
    ) {
        self.error = None;
        let request = self
            .store
            .read(cx)
            .bridge()
            .send(|request_id| CoreCommand::Account(build(request_id)));
        self.cleanup_request = Some(request);
        cx.notify();
    }

    fn start_cleanup(&mut self, cx: &mut Context<Self>) {
        if can_start(&self.state(cx).device_cleanup) {
            self.send_cleanup(cx, |request_id| AccountCommand::StartDeviceCleanup {
                request_id,
            });
        }
    }

    fn erase_anyway(&mut self, cx: &mut Context<Self>) {
        if can_erase_anyway(&self.state(cx).device_cleanup) {
            self.send_cleanup(cx, |request_id| {
                AccountCommand::EraseDeviceCleanupLocalDataAnyway { request_id }
            });
        }
    }

    /// The account password, which only travels in the command. The field is
    /// emptied before anything else happens.
    pub(super) fn submit_cleanup_password(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(flow_id) = password_flow(&self.state(cx).device_cleanup) else {
            return;
        };
        let password = crate::settings::ui::take(&self.cleanup_password, window, cx);
        if password.is_empty() {
            return;
        }
        let password = AuthSecret::new(password);
        self.send_cleanup(cx, |request_id| AccountCommand::SubmitDeviceCleanupUia {
            request_id,
            flow_id,
            password,
        });
    }

    fn ask(
        &self,
        title: &'static str,
        copy: &'static str,
        confirm_label: &'static str,
        then: fn(&mut Self, &mut Context<Self>),
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let this = cx.weak_entity();
        confirm(
            window,
            cx,
            t(title),
            t(copy),
            t(confirm_label),
            move |_, cx| {
                this.update(cx, then).ok();
            },
        );
    }

    /// What the card shows for the cleanup, if anything. `offer` is whether
    /// the screen is one where the way out is put forward.
    pub(super) fn cleanup_part(
        &mut self,
        state: &AppState,
        offer: bool,
        cx: &mut Context<Self>,
    ) -> Option<Div> {
        if !owns_surface(&state.session) {
            return None;
        }
        let text = |id: &'static str| Some(v_flex().child(crate::ui::muted(t(id), cx)));
        let alert = |id: &'static str| Alert::error(id, t(id));
        let button = |id: &'static str, label: &'static str| {
            Button::new(id).w_full().outline().label(t(label))
        };
        match state.device_cleanup {
            DeviceCleanupState::Idle => None,
            DeviceCleanupState::Offered { .. } if !offer => None,
            DeviceCleanupState::Offered { .. } => Some(
                v_flex().child(
                    button("cleanup-offer", "gate.cleanupOffer")
                        .danger()
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.ask(
                                "gate.cleanupDialogTitle",
                                "gate.cleanupDialogCopy",
                                "gate.cleanupConfirm",
                                Self::start_cleanup,
                                window,
                                cx,
                            )
                        })),
                ),
            ),
            DeviceCleanupState::ResolvingRemote { .. } => text("gate.cleanupResolving"),
            DeviceCleanupState::RemovingRemote { .. } => text("gate.cleanupRemoving"),
            DeviceCleanupState::AwaitingUia { .. } => Some(
                v_flex()
                    .gap_2()
                    .child(Self::field_of(
                        t("gate.cleanupAccountPassword"),
                        &self.cleanup_password,
                        InputContentType::Password,
                        false,
                    ))
                    .child(
                        Button::new("cleanup-continue")
                            .primary()
                            .w_full()
                            .label(t("gate.cleanupContinue"))
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.submit_cleanup_password(window, cx)
                            })),
                    ),
            ),
            DeviceCleanupState::RemoteFailed { .. } => Some(
                v_flex()
                    .gap_2()
                    .child(alert("gate.cleanupRemoteFailed"))
                    .child(
                        button("cleanup-retry", "gate.cleanupRetryRemote")
                            .on_click(cx.listener(|this, _, _, cx| this.start_cleanup(cx))),
                    )
                    .child(
                        button("cleanup-erase-anyway", "gate.cleanupEraseAnywayOffer")
                            .danger()
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.ask(
                                    "gate.cleanupEraseAnywayTitle",
                                    "gate.cleanupEraseAnywayCopy",
                                    "gate.cleanupEraseAnywayConfirm",
                                    Self::erase_anyway,
                                    window,
                                    cx,
                                )
                            })),
                    ),
            ),
            DeviceCleanupState::ResettingLocal { .. } => text("gate.cleanupResettingLocal"),
            DeviceCleanupState::ErasingLocalAnyway { .. } => text("gate.cleanupErasingLocal"),
            DeviceCleanupState::LocalResetFailed { .. } => Some(
                v_flex()
                    .gap_2()
                    .child(alert("gate.cleanupLocalFailed"))
                    .child(
                        button("cleanup-retry-local", "gate.cleanupRetryLocal")
                            .on_click(cx.listener(|this, _, _, cx| this.start_cleanup(cx))),
                    ),
            ),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::prelude::v1::test;
    use koushi_gpui_bridge::state::{
        DeviceCleanupAuthMode, DeviceCleanupFailureKind, DeviceCleanupLocalMode,
        DeviceCleanupOfferReason, DeviceCleanupRemoteOutcome,
    };

    const ALL: [DeviceCleanupState; 9] = [
        DeviceCleanupState::Idle,
        DeviceCleanupState::Offered {
            reason: DeviceCleanupOfferReason::RecoveryFailed,
        },
        DeviceCleanupState::ResolvingRemote { request_id: 1 },
        DeviceCleanupState::RemovingRemote {
            request_id: 1,
            auth_mode: DeviceCleanupAuthMode::Unknown,
        },
        DeviceCleanupState::AwaitingUia {
            request_id: 1,
            flow_id: 7,
        },
        DeviceCleanupState::RemoteFailed {
            request_id: 1,
            auth_mode: DeviceCleanupAuthMode::Unknown,
            failure: DeviceCleanupFailureKind::Network,
        },
        DeviceCleanupState::ResettingLocal {
            request_id: 1,
            mode: DeviceCleanupLocalMode::RemoteRemoved {
                outcome: DeviceCleanupRemoteOutcome::Success,
            },
        },
        DeviceCleanupState::LocalResetFailed {
            request_id: 1,
            mode: DeviceCleanupLocalMode::RemoteMayRemain,
            failure: DeviceCleanupFailureKind::LocalData,
        },
        DeviceCleanupState::ErasingLocalAnyway { request_id: 1 },
    ];

    #[test]
    fn erasing_anyway_is_only_for_a_failed_removal() {
        let allowed: Vec<_> = ALL.iter().filter(|s| can_erase_anyway(s)).collect();
        assert_eq!(allowed.len(), 1);
        assert!(matches!(
            allowed[0],
            DeviceCleanupState::RemoteFailed { .. }
        ));
    }

    #[test]
    fn a_start_is_only_taken_when_core_offers_or_a_step_failed() {
        let starts = ALL.iter().filter(|s| can_start(s)).count();
        assert_eq!(starts, 3);
        assert!(!can_start(&DeviceCleanupState::Idle));
        assert!(!can_start(&DeviceCleanupState::ErasingLocalAnyway {
            request_id: 1
        }));
    }

    #[test]
    fn the_password_goes_only_to_the_flow_core_waits_on() {
        let flows: Vec<_> = ALL.iter().filter_map(password_flow).collect();
        assert_eq!(flows, [7]);
    }

    #[test]
    fn only_the_gate_shows_it() {
        assert!(!owns_surface(&SessionState::SignedOut));
        assert!(!owns_surface(&SessionState::LoggingOut));
    }
}
