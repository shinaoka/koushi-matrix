//! This account's sessions: which are trusted, verifying another session,
//! signing others out (with the password step when the server wants it).

use gpui_kit::{
    component::{
        Disableable as _, Icon, Sizable as _, WindowExt as _,
        button::{Button, ButtonVariants as _},
        h_flex,
        input::InputState,
        v_flex,
    },
    prelude::FluentBuilder as _,
    *,
};
use koushi_gpui_bridge::{
    protocol::{AccountCommand, CoreCommand, SyncCommand},
    state::{
        AccountManagementOperation, AccountManagementState, AppState, AuthSecret,
        CurrentDeviceTrustState, CurrentSessionBackupState, CurrentSessionStatusFailureKind,
        CurrentSessionStatusState, CurrentSessionSyncState, DeviceTrustLevel, DeviceTrustSummary,
        OtherSessionsSignOutAuth, OtherSessionsSignOutCapability, OwnIdentityVerification,
        SessionAuthenticationMethod, SessionState, SessionStatusRefreshTrigger, SyncState,
        VerificationTarget,
    },
};

mod access_token;

use super::{
    account::{account_url, manage_account_button},
    confirm_sign_out, ui, uia,
};
use crate::{
    i18n::{t, tf},
    store::Store,
};

/// Asks Core for what the Sessions page shows. Called when Settings opens.
pub fn refresh(store: &Entity<Store>, cx: &mut App) {
    ui::send(store, cx, t("sessionStatus.recheck"), |request_id| {
        CoreCommand::Account(AccountCommand::RefreshCurrentSessionStatus {
            request_id,
            trigger: SessionStatusRefreshTrigger::Open,
        })
    });
    ui::send(store, cx, t("sessionStatus.recheck"), |request_id| {
        CoreCommand::Account(AccountCommand::LoadAccountManagementCapabilities { request_id })
    });
    // The Encryption page shows what Core last inspected; ask again.
    ui::send(store, cx, t("sessionStatus.recheck"), |request_id| {
        CoreCommand::Account(AccountCommand::RetrySecureBackupInspection { request_id })
    });
    ui::send(store, cx, t("sessionStatus.recheck"), |request_id| {
        CoreCommand::Account(AccountCommand::RetryCurrentDeviceTrustDiscovery { request_id })
    });
}

fn trust_text(level: DeviceTrustLevel) -> SharedString {
    t(match level {
        DeviceTrustLevel::Verified => "trust.deviceVerified",
        DeviceTrustLevel::Unverified => "trust.deviceUnverified",
        DeviceTrustLevel::Blocked => "trust.deviceBlocked",
        DeviceTrustLevel::Unknown => "trust.deviceUnknown",
    })
}

/// The sessions other than this one that are not verified.
pub(crate) fn unverified_others(devices: &[DeviceTrustSummary]) -> Vec<&DeviceTrustSummary> {
    devices
        .iter()
        .filter(|d| !d.is_current && d.trust_level != DeviceTrustLevel::Verified)
        .collect()
}

pub(crate) fn device_title(device: &DeviceTrustSummary) -> String {
    device
        .display_name
        .as_deref()
        .map(str::trim)
        .filter(|name| !name.is_empty())
        .map(|name| format!("{name} ({})", device.device_id))
        .unwrap_or_else(|| device.device_id.clone())
}

pub struct SessionsPage {
    store: Entity<Store>,
    uia: Entity<uia::UiaPrompt>,
    token: Entity<access_token::AccessTokenSection>,
    _observe: Subscription,
}

impl SessionsPage {
    pub fn new(store: Entity<Store>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let observe = cx.observe(&store, |_, _, cx| cx.notify());
        let uia = cx.new(|cx| uia::UiaPrompt::new(store.clone(), window, cx));
        let token = cx.new(|cx| access_token::AccessTokenSection::new(store.clone(), cx));
        Self {
            store,
            uia,
            token,
            _observe: observe,
        }
    }

    /// Called when the page is left: a shown access token is hidden.
    pub fn leave(&mut self, cx: &mut Context<Self>) {
        self.token.update(cx, |token, cx| token.hide(cx));
    }

    fn verify(&mut self, device: &DeviceTrustSummary, cx: &mut Context<Self>) {
        let target = VerificationTarget {
            user_id: device.user_id.clone(),
            device_id: device.device_id.clone(),
        };
        ui::send(&self.store, cx, t("trust.verification"), |request_id| {
            CoreCommand::Account(AccountCommand::RequestVerification { request_id, target })
        });
    }

    fn recheck(&mut self, cx: &mut Context<Self>) {
        ui::send(&self.store, cx, t("sessionStatus.recheck"), |request_id| {
            CoreCommand::Account(AccountCommand::RefreshCurrentSessionStatus {
                request_id,
                trigger: SessionStatusRefreshTrigger::Manual,
            })
        });
    }

    fn verify_this_session(&mut self, cx: &mut Context<Self>) {
        ui::send(&self.store, cx, t("trust.verification"), |request_id| {
            CoreCommand::Account(AccountCommand::StartOwnUserSas {
                request_id,
                flow_id: request_id.sequence,
            })
        });
    }

    fn sign_out(
        &mut self,
        devices: Vec<DeviceTrustSummary>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let store = self.store.clone();
        let view = cx.new(|cx| SignOutDialog::new(store, devices, window, cx));
        window.open_dialog(cx, move |dialog, _, _| {
            dialog
                .title(t("ownSessions.signOutAction"))
                .w(px(440.))
                .on_ok(|_, _, _| false)
                .child(view.clone())
        });
    }
}

impl Render for SessionsPage {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let state = self.store.read(cx).state().clone();
        let devices = &state.e2ee_trust.devices;
        let current = devices.iter().find(|d| d.is_current).cloned();
        let others: Vec<DeviceTrustSummary> =
            devices.iter().filter(|d| !d.is_current).cloned().collect();
        let can_sign_out = matches!(
            state
                .account_management_capabilities
                .sign_out_other_sessions,
            OtherSessionsSignOutCapability::Enabled { .. }
        );
        let unverified: Vec<DeviceTrustSummary> =
            unverified_others(devices).into_iter().cloned().collect();
        let this_trust = current.as_ref().map(|d| d.trust_level);

        let other_rows = others.iter().enumerate().map(|(index, device)| {
            let verified = device.trust_level == DeviceTrustLevel::Verified;
            let subtitle = device
                .last_seen_ts
                .map(crate::format::moment)
                .map(|time| tf("ownSessions.lastSeen", &[("time", &time)]));
            let (for_verify, for_out) = (device.clone(), device.clone());
            h_flex()
                .gap_2()
                .items_center()
                .child(
                    v_flex()
                        .flex_1()
                        .min_w_0()
                        .child(
                            div()
                                .id(("session-title", index))
                                .text_sm()
                                .truncate()
                                .child(device_title(device)),
                        )
                        .child(crate::ui::muted(
                            match subtitle {
                                Some(text) => {
                                    format!("{} · {text}", trust_text(device.trust_level))
                                }
                                None => trust_text(device.trust_level).to_string(),
                            },
                            cx,
                        )),
                )
                .when(!verified, |this| {
                    this.child(
                        Button::new(("verify-session", index))
                            .outline()
                            .small()
                            .label(t("trust.verification"))
                            .on_click(
                                cx.listener(move |this, _, _, cx| this.verify(&for_verify, cx)),
                            ),
                    )
                })
                .when(can_sign_out, |this| {
                    this.child(
                        Button::new(("sign-out-session", index))
                            .ghost()
                            .small()
                            .label(t("ownSessions.signOut"))
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.sign_out(vec![for_out.clone()], window, cx)
                            })),
                    )
                })
        });

        let (user, device, homeserver) = match &state.session {
            SessionState::Ready(info) | SessionState::Locked(info) => (
                info.user_id.clone(),
                info.device_id.clone(),
                info.homeserver.clone(),
            ),
            _ => Default::default(),
        };
        let status = &state.current_session_status;
        let details = status.details();
        let checking = matches!(status, CurrentSessionStatusState::Checking { .. });
        let unavailable = || t("sessionStatus.unavailable");
        let verification_text = |v: CurrentDeviceTrustState| {
            t(match v {
                CurrentDeviceTrustState::Verified => "sessionStatus.verified",
                CurrentDeviceTrustState::Unverified => "sessionStatus.unverified",
                CurrentDeviceTrustState::Unknown => "sessionStatus.unknown",
            })
        };
        let rows: Vec<(SharedString, SharedString)> = vec![
            (t("settings.homeserver"), homeserver.into()),
            (t("settings.userId"), user.clone().into()),
            (t("settings.device"), device.into()),
            (
                t("sessionStatus.authentication"),
                details.map_or_else(
                    || t("sessionStatus.unknown"),
                    |d| {
                        t(match d.authentication_method {
                            SessionAuthenticationMethod::Password => "sessionStatus.authPassword",
                            SessionAuthenticationMethod::Sso => "sessionStatus.authSso",
                            SessionAuthenticationMethod::OAuth => "sessionStatus.authOauth",
                            SessionAuthenticationMethod::Token => "sessionStatus.authToken",
                            SessionAuthenticationMethod::Unknown => "sessionStatus.unknown",
                        })
                    },
                ),
            ),
            (
                t("sessionStatus.sync"),
                details.map_or_else(unavailable, |d| {
                    t(match d.sync_state {
                        CurrentSessionSyncState::Running => "sessionStatus.syncRunning",
                        CurrentSessionSyncState::Starting => "sessionStatus.syncStarting",
                        CurrentSessionSyncState::Error => "sessionStatus.syncError",
                        CurrentSessionSyncState::Stopped => "sessionStatus.syncStopped",
                    })
                }),
            ),
            (
                t("sessionStatus.title"),
                match status {
                    CurrentSessionStatusState::Idle => t("sessionStatus.notChecked"),
                    CurrentSessionStatusState::Checking { .. } => t("sessionStatus.checking"),
                    CurrentSessionStatusState::Ready { details, .. } => {
                        verification_text(details.verification)
                    }
                    CurrentSessionStatusState::Failed { .. } => t("sessionStatus.failed"),
                },
            ),
            (
                t("sessionStatus.deviceName"),
                details
                    .and_then(|d| d.device_display_name.clone())
                    .map_or_else(unavailable, SharedString::from),
            ),
            (
                t("sessionStatus.verification"),
                details.map_or_else(
                    || t("sessionStatus.unknown"),
                    |d| verification_text(d.verification),
                ),
            ),
            (
                t("sessionStatus.ownerCrossSigning"),
                details.map_or_else(unavailable, |d| {
                    t(if d.is_cross_signed_by_owner {
                        "sessionStatus.crossSigned"
                    } else {
                        "sessionStatus.notCrossSigned"
                    })
                }),
            ),
            (
                t("sessionStatus.identity"),
                details.map_or_else(unavailable, |d| {
                    t(match d.own_identity_verification {
                        OwnIdentityVerification::Missing => "sessionStatus.identityMissing",
                        OwnIdentityVerification::Unverified => "sessionStatus.identityUnverified",
                        OwnIdentityVerification::Verified => "sessionStatus.identityVerified",
                    })
                }),
            ),
            (
                t("sessionStatus.keyBackup"),
                details.map_or_else(unavailable, |d| {
                    t(match d.key_backup {
                        CurrentSessionBackupState::Ready => "sessionStatus.backupReady",
                        CurrentSessionBackupState::Disabled => "sessionStatus.backupDisabled",
                        CurrentSessionBackupState::Unknown => "sessionStatus.unknown",
                    })
                }),
            ),
            (
                t("sessionStatus.lastChecked"),
                details.map_or_else(unavailable, |d| {
                    SharedString::from(crate::format::moment(d.checked_at_ms))
                }),
            ),
        ];
        let failure = match status {
            CurrentSessionStatusState::Failed { kind, .. } => Some(t(match kind {
                CurrentSessionStatusFailureKind::Sdk => "sessionStatus.failureSdk",
                CurrentSessionStatusFailureKind::TimedOut => "sessionStatus.failureTimedOut",
                CurrentSessionStatusFailureKind::Unavailable => "sessionStatus.failureUnavailable",
                CurrentSessionStatusFailureKind::ConnectivityUnavailable => {
                    "sessionStatus.failureConnectivityUnavailable"
                }
                CurrentSessionStatusFailureKind::Authentication => {
                    "sessionStatus.failureAuthentication"
                }
                CurrentSessionStatusFailureKind::Network => "sessionStatus.failureNetwork",
                CurrentSessionStatusFailureKind::Server => "sessionStatus.failureServer",
            })),
            _ => None,
        };
        let failed = failure.is_some();
        let signed_in = !user.is_empty();
        let device_id = match &state.session {
            SessionState::Ready(info) | SessionState::Locked(info) => info.device_id.clone(),
            _ => String::new(),
        };
        let can_restart = match &state.sync {
            SyncState::Stopped | SyncState::Failed { .. } => true,
            SyncState::Reconnecting { reason } => reason != "sync_failed_auth",
            SyncState::Starting | SyncState::Running => false,
        };
        let manage_url = account_url(&state);
        let uia_waiting = matches!(
            state.account_management,
            AccountManagementState::AwaitingUia { .. }
        );

        v_flex()
            .gap_5()
            .child(
                ui::section(t("settings.session"), cx)
                    .gap_3()
                    .child(
                        div()
                            .id("session-details")
                            .test_support()
                            .child(ui::details(rows, cx)),
                    )
                    .when_some(failure, |this, text| {
                        this.child(crate::ui::problem(text, cx))
                    })
                    .child(
                        h_flex()
                            .gap_2()
                            .flex_wrap()
                            .child(
                                Button::new("session-recheck")
                                    .outline()
                                    .small()
                                    .label(if checking {
                                        t("sessionStatus.checking")
                                    } else if failed {
                                        t("sessionStatus.retry")
                                    } else {
                                        t("sessionStatus.recheck")
                                    })
                                    .disabled(checking)
                                    .on_click(cx.listener(|this, _, _, cx| this.recheck(cx))),
                            )
                            .when(this_trust != Some(DeviceTrustLevel::Verified), |this| {
                                this.child(
                                    Button::new("verify-this-session")
                                        .outline()
                                        .small()
                                        .label(t("gate.otherDevice"))
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.verify_this_session(cx)
                                        })),
                                )
                            })
                            .child(
                                Button::new("copy-device-id")
                                    .outline()
                                    .small()
                                    .label(t("sessionStatus.copyDeviceId"))
                                    .disabled(device_id.is_empty())
                                    .on_click(move |_, _, cx| {
                                        cx.write_to_clipboard(ClipboardItem::new_string(
                                            device_id.clone(),
                                        ));
                                    }),
                            )
                            .when(can_restart && signed_in, |this| {
                                this.child(
                                    Button::new("restart-sync")
                                        .outline()
                                        .small()
                                        .label(t("action.restartSync"))
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            ui::send(
                                                &this.store,
                                                cx,
                                                t("action.restartSync"),
                                                |request_id| {
                                                    CoreCommand::Sync(SyncCommand::Restart {
                                                        request_id,
                                                    })
                                                },
                                            );
                                        })),
                                )
                            })
                            .when_some(manage_url, |this, url| {
                                this.child(manage_account_button("manage-account-sessions", url))
                            })
                            .child(
                                Button::new("sign-out")
                                    .outline()
                                    .small()
                                    .icon(Icon::empty().path("icons/log-out.svg"))
                                    .label(if signed_in {
                                        tf("settings.signOutAccount", &[("account", &user)])
                                    } else {
                                        t("settings.signOut")
                                    })
                                    .disabled(!signed_in)
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        confirm_sign_out(this.store.clone(), window, cx)
                                    })),
                            ),
                    ),
            )
            .when(uia_waiting, |this| this.child(self.uia.clone()))
            .child(
                crate::ui::section(t("ownSessions.otherSessions"), cx)
                    .gap_3()
                    .when(others.is_empty(), |this| {
                        this.child(crate::ui::muted(t("ownSessions.none"), cx))
                    })
                    .children(other_rows)
                    .when(can_sign_out && !unverified.is_empty(), |this| {
                        let count = unverified.len().to_string();
                        this.child(
                            h_flex().child(
                                Button::new("sign-out-unverified")
                                    .danger()
                                    .small()
                                    .label(tn_unverified(&count))
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        this.sign_out(unverified.clone(), window, cx)
                                    })),
                            ),
                        )
                    })
                    .child(crate::ui::muted(
                        t(if can_sign_out {
                            "ownSessions.signOutHintInKoushi"
                        } else {
                            "ownSessions.signOutHintOtherClient"
                        }),
                        cx,
                    )),
            )
            .child(self.status_note(&state, cx))
            .when(signed_in, |this| this.child(self.token.clone()))
    }
}

fn tn_unverified(count: &str) -> SharedString {
    tf("ownSessions.signOutUnverified", &[("count", count)])
}

impl SessionsPage {
    fn status_note(&self, state: &AppState, cx: &App) -> Div {
        match &state.account_management {
            AccountManagementState::Failed {
                operation: AccountManagementOperation::SignOutOtherSessions,
                kind,
                ..
            } => crate::ui::problem(uia::failure_text(*kind), cx),
            _ => div(),
        }
    }
}

/// Confirms signing out some sessions and asks for the password when the
/// server needs it.
struct SignOutDialog {
    store: Entity<Store>,
    devices: Vec<DeviceTrustSummary>,
    password: Entity<InputState>,
    started: bool,
    _subscriptions: Vec<Subscription>,
}

impl SignOutDialog {
    fn new(
        store: Entity<Store>,
        devices: Vec<DeviceTrustSummary>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let password = ui::secret_input("ownSessions.signOutPassword", window, cx);
        let observe = cx.observe_in(&store, window, |this, store, window, cx| {
            // The dialog ends with the operation it started.
            if this.started
                && matches!(
                    store.read(cx).state().account_management,
                    AccountManagementState::Succeeded {
                        operation: AccountManagementOperation::SignOutOtherSessions,
                        ..
                    }
                )
            {
                crate::ui::close_dialog(window, cx);
            }
            cx.notify();
        });
        let typing = ui::watch_input(
            &password,
            window,
            cx,
            |_, _| {},
            |this, window, cx| this.submit(window, cx),
        );
        Self {
            store,
            devices,
            password,
            started: false,
            _subscriptions: vec![observe, typing],
        }
    }

    fn needs_password(&self, cx: &App) -> bool {
        matches!(
            self.store
                .read(cx)
                .state()
                .account_management_capabilities
                .sign_out_other_sessions,
            OtherSessionsSignOutCapability::Enabled {
                auth: OtherSessionsSignOutAuth::Password
            }
        )
    }

    fn submit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let needs_password = self.needs_password(cx);
        let password = needs_password.then(|| ui::take(&self.password, window, cx));
        if password.as_ref().is_some_and(|p| p.is_empty()) {
            return;
        }
        let device_ids: Vec<String> = self.devices.iter().map(|d| d.device_id.clone()).collect();
        self.started = true;
        ui::send(
            &self.store,
            cx,
            t("ownSessions.signOutAction"),
            |request_id| {
                CoreCommand::Account(AccountCommand::SignOutOtherSessions {
                    request_id,
                    device_ids,
                    password: password.map(AuthSecret::new),
                })
            },
        );
        cx.notify();
    }
}

impl Render for SignOutDialog {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let state = self.store.read(cx).state().clone();
        let working = self.started
            && matches!(
                state.account_management,
                AccountManagementState::Working {
                    operation: AccountManagementOperation::SignOutOtherSessions,
                    ..
                } | AccountManagementState::AwaitingUia {
                    operation: AccountManagementOperation::SignOutOtherSessions,
                    ..
                }
            );
        let failed = match &state.account_management {
            AccountManagementState::Failed {
                operation: AccountManagementOperation::SignOutOtherSessions,
                kind,
                ..
            } if self.started => Some(match kind {
                koushi_gpui_bridge::state::AuthFailureKind::InvalidCredentials
                | koushi_gpui_bridge::state::AuthFailureKind::Forbidden => {
                    t("ownSessions.signOutWrongPassword")
                }
                koushi_gpui_bridge::state::AuthFailureKind::Unsupported => {
                    t("ownSessions.signOutUnsupported")
                }
                koushi_gpui_bridge::state::AuthFailureKind::RateLimited => {
                    t("ownSessions.signOutRateLimited")
                }
                other => uia::failure_text(*other),
            }),
            _ => None,
        };
        let needs_password = self.needs_password(cx);
        let empty = needs_password && self.password.read(cx).value().is_empty();
        v_flex()
            .gap_3()
            .child(div().text_sm().child(tf(
                "ownSessions.signOutIntro",
                &[("count", &self.devices.len().to_string())],
            )))
            .child(
                v_flex()
                    .gap_1()
                    .children(self.devices.iter().enumerate().map(|(i, d)| {
                        div()
                            .id(("sign-out-device", i))
                            .text_sm()
                            .truncate()
                            .child(format!("• {}", device_title(d)))
                    })),
            )
            .child(crate::ui::muted(t("ownSessions.signOutConsequence"), cx))
            .child(if needs_password {
                ui::labelled(t("ownSessions.signOutPassword"), &self.password, working)
            } else {
                crate::ui::muted(t("ownSessions.signOutNoPassword"), cx)
            })
            .when_some(failed, |this, text| {
                this.child(crate::ui::problem(text, cx))
            })
            .when(working, |this| {
                this.child(crate::ui::muted(t("ownSessions.signOutWorking"), cx))
            })
            .child(
                h_flex().justify_end().child(
                    Button::new("sign-out-confirm")
                        .danger()
                        .label(t("ownSessions.signOutAction"))
                        .loading(working)
                        .disabled(working || empty)
                        .on_click(cx.listener(|this, _, window, cx| this.submit(window, cx))),
                ),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn device(id: &str, trust: DeviceTrustLevel, current: bool) -> DeviceTrustSummary {
        DeviceTrustSummary {
            user_id: "@a:b".into(),
            device_id: id.into(),
            trust_level: trust,
            display_name: None,
            last_seen_ts: None,
            is_current: current,
        }
    }

    #[core::prelude::v1::test]
    fn only_other_unverified_sessions_are_offered_for_sign_out() {
        let devices = [
            device("ME", DeviceTrustLevel::Unverified, true),
            device("A", DeviceTrustLevel::Verified, false),
            device("B", DeviceTrustLevel::Unverified, false),
            device("C", DeviceTrustLevel::Unknown, false),
        ];
        let ids: Vec<_> = unverified_others(&devices)
            .iter()
            .map(|d| d.device_id.as_str())
            .collect();
        assert_eq!(ids, ["B", "C"]);
    }

    #[core::prelude::v1::test]
    fn a_session_is_titled_by_name_and_id() {
        let mut d = device("X1", DeviceTrustLevel::Verified, false);
        assert_eq!(device_title(&d), "X1");
        d.display_name = Some(" Laptop ".into());
        assert_eq!(device_title(&d), "Laptop (X1)");
    }
}
