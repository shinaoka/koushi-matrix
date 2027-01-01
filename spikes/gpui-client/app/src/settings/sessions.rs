//! This account's sessions: which are trusted, verifying another session,
//! signing others out (with the password step when the server wants it).

use gpui_kit::{
    base::TestTextExt as _,
    component::{
        ActiveTheme as _, Disableable as _, Icon, Sizable as _, WindowExt as _,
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
        AccountManagementOperation, AccountManagementState, AppState, AuthFailureKind, AuthSecret,
        CurrentDeviceTrustState, CurrentSessionBackupState, CurrentSessionStatusDetails,
        CurrentSessionStatusFailureKind, CurrentSessionStatusState, CurrentSessionSyncState,
        DeviceTrustLevel, DeviceTrustSummary, OtherSessionsSignOutAuth,
        OtherSessionsSignOutCapability, OwnIdentityVerification, SecureBackupGateState,
        SessionAuthenticationMethod, SessionState, SessionStatusRefreshTrigger, SyncState,
        VerificationTarget, secure_backup_failure_is_retryable,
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

/// #2086: mirrors desktop's `secureBackupFocusRecheckDue`: only ask Core to
/// re-inspect when the gate is not operational and holds a retryable failure.
/// A healthy (`Ready`), uploading, checking, or non-retryable gate is left
/// alone so opening Settings never drops a working gate to `Checking`.
fn should_recheck_secure_backup_on_open(gate: &SecureBackupGateState) -> bool {
    if gate.backup_is_ready() {
        return false;
    }
    match gate.failure() {
        Some((kind, detail)) => secure_backup_failure_is_retryable(kind, detail),
        None => false,
    }
}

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
    let gate = store.read(cx).state().secure_backup_gate.clone();
    if should_recheck_secure_backup_on_open(&gate) {
        // The Encryption page shows what Core last inspected; ask again only
        // when a retryable failure might have cleared.
        ui::send(store, cx, t("sessionStatus.recheck"), |request_id| {
            CoreCommand::Account(AccountCommand::RetrySecureBackupInspection { request_id })
        });
    }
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

fn current_session_failure_text(kind: CurrentSessionStatusFailureKind) -> SharedString {
    t(match kind {
        CurrentSessionStatusFailureKind::Sdk => "sessionStatus.failureSdk",
        CurrentSessionStatusFailureKind::TimedOut => "sessionStatus.failureTimedOut",
        CurrentSessionStatusFailureKind::Unavailable => "sessionStatus.failureUnavailable",
        CurrentSessionStatusFailureKind::ConnectivityUnavailable => {
            "sessionStatus.failureConnectivityUnavailable"
        }
        CurrentSessionStatusFailureKind::Authentication => "sessionStatus.failureAuthentication",
        CurrentSessionStatusFailureKind::Network => "sessionStatus.failureNetwork",
        CurrentSessionStatusFailureKind::Server => "sessionStatus.failureServer",
    })
}

/// #2086: the same truth as the send-blocked notice. A session check can
/// predate a failed inspection, so the gate decides while it is neither
/// operational nor merely checking.
pub(super) fn gate_marks_backup_not_ready(signed_in: bool, gate: &SecureBackupGateState) -> bool {
    signed_in && !gate.backup_is_ready() && !matches!(gate, SecureBackupGateState::Checking)
}

fn key_backup_value(
    signed_in: bool,
    gate: &SecureBackupGateState,
    details: Option<&CurrentSessionStatusDetails>,
) -> SharedString {
    if gate_marks_backup_not_ready(signed_in, gate) {
        return t("sessionStatus.backupNotReady");
    }
    details.map_or_else(
        || t("sessionStatus.unavailable"),
        |d| {
            t(match d.key_backup {
                CurrentSessionBackupState::Ready => "sessionStatus.backupReady",
                CurrentSessionBackupState::Disabled => "sessionStatus.backupDisabled",
                CurrentSessionBackupState::Unknown => "sessionStatus.unknown",
            })
        },
    )
}

/// Where other sessions can be signed out: the server's account page,
/// Koushi itself, or another Matrix client.
fn sign_out_hint_id(has_manage_url: bool, can_sign_out: bool) -> &'static str {
    if has_manage_url {
        "ownSessions.signOutHint"
    } else if can_sign_out {
        "ownSessions.signOutHintInKoushi"
    } else {
        "ownSessions.signOutHintOtherClient"
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum AlertRetry {
    SecureBackup,
    Sync,
}

#[derive(Clone, Debug, Eq, PartialEq)]
struct RuntimeAlert {
    id: &'static str,
    title: SharedString,
    detail: SharedString,
    warning: bool,
    retry: Option<AlertRetry>,
}

fn runtime_alerts(state: &AppState) -> Vec<RuntimeAlert> {
    let mut alerts = Vec::new();
    let secure_backup_degraded = matches!(state.session, SessionState::Ready(_))
        && state.conversation_access().readable
        && !matches!(
            state.secure_backup_gate,
            SecureBackupGateState::Ready | SecureBackupGateState::Checking
        );
    if secure_backup_degraded {
        let failure = state.secure_backup_gate.failure();
        let retry_can_help = match failure {
            None => true,
            Some((kind, detail)) => secure_backup_failure_is_retryable(kind, detail),
        };
        let lead = t(if retry_can_help {
            "gate.secureBackupRuntimeDegraded"
        } else {
            "gate.secureBackupRuntimeBlocked"
        });
        let detail = match failure {
            Some((kind, detail)) => {
                let explanation =
                    crate::session::secure_backup::failure_presentation(kind, detail.as_ref())
                        .explanation;
                format!("{lead} {explanation}").into()
            }
            None => lead,
        };
        alerts.push(RuntimeAlert {
            id: "runtime-alert-secure-backup",
            title: t("sessionStatus.runtimeAlertSecureBackup"),
            detail,
            warning: true,
            retry: Some(AlertRetry::SecureBackup),
        });
    }
    match &state.sync {
        SyncState::Reconnecting { reason } => alerts.push(RuntimeAlert {
            id: "runtime-alert-sync",
            title: t("sessionStatus.sync"),
            detail: crate::sidebar::sync_text(
                "sync.reconnecting",
                "sync.reconnectingWithReason",
                reason,
            ),
            warning: true,
            retry: state.sync.offers_retry().then_some(AlertRetry::Sync),
        }),
        SyncState::Failed { reason } => alerts.push(RuntimeAlert {
            id: "runtime-alert-sync",
            title: t("sessionStatus.sync"),
            detail: crate::sidebar::sync_text("sync.failed", "sync.failedWithReason", reason),
            warning: false,
            retry: state.sync.offers_retry().then_some(AlertRetry::Sync),
        }),
        SyncState::Starting | SyncState::Running | SyncState::Stopped => {}
    }
    if let CurrentSessionStatusState::Failed { kind, .. } = &state.current_session_status {
        let connectivity = matches!(
            kind,
            CurrentSessionStatusFailureKind::TimedOut
                | CurrentSessionStatusFailureKind::ConnectivityUnavailable
                | CurrentSessionStatusFailureKind::Network
        );
        alerts.push(RuntimeAlert {
            id: "runtime-alert-session",
            title: t(if connectivity {
                "sessionStatus.connectionUnavailable"
            } else {
                "sessionStatus.failed"
            }),
            detail: current_session_failure_text(*kind),
            warning: connectivity,
            retry: None,
        });
    }
    alerts
}

fn sign_out_failure_text(
    kind: AuthFailureKind,
    auth_is_no_password: bool,
    sent_password: bool,
) -> SharedString {
    match kind {
        AuthFailureKind::Forbidden if auth_is_no_password && !sent_password => {
            t("ownSessions.signOutPasswordRequired")
        }
        AuthFailureKind::InvalidCredentials | AuthFailureKind::Forbidden => {
            t("ownSessions.signOutWrongPassword")
        }
        AuthFailureKind::Unsupported => t("ownSessions.signOutUnsupported"),
        AuthFailureKind::RateLimited => t("ownSessions.signOutRateLimited"),
        other => uia::failure_text(other),
    }
}

fn account_management_request_id(state: &AccountManagementState) -> Option<u64> {
    match state {
        AccountManagementState::Idle => None,
        AccountManagementState::Working { request_id, .. }
        | AccountManagementState::AwaitingUia { request_id, .. }
        | AccountManagementState::Succeeded { request_id, .. }
        | AccountManagementState::Failed { request_id, .. } => Some(*request_id),
    }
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
    retrying_secure_backup: Option<Task<()>>,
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
            retrying_secure_backup: None,
            _observe: observe,
        }
    }

    /// Called when the page is left: a shown access token is hidden.
    pub fn leave(&mut self, cx: &mut Context<Self>) {
        self.token.update(cx, |token, cx| token.hide(cx));
    }

    fn restart_sync(&mut self, cx: &mut Context<Self>) {
        ui::send(&self.store, cx, t("action.restartSync"), |request_id| {
            CoreCommand::Sync(SyncCommand::Restart { request_id })
        });
    }

    fn retry_secure_backup(&mut self, cx: &mut Context<Self>) {
        if self.retrying_secure_backup.is_some()
            || matches!(
                self.store.read(cx).state().secure_backup_gate,
                SecureBackupGateState::Checking
            )
        {
            return;
        }
        ui::send(&self.store, cx, t("gate.secureBackupRetry"), |request_id| {
            CoreCommand::Account(AccountCommand::RetrySecureBackupInspection { request_id })
        });
        // A second command would make Core discard the look that is settling.
        self.retrying_secure_backup = Some(cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(std::time::Duration::from_secs(3))
                .await;
            this.update(cx, |this, cx| {
                this.retrying_secure_backup = None;
                cx.notify();
            })
            .ok();
        }));
        cx.notify();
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
        let signed_in = !user.is_empty();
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
                key_backup_value(signed_in, &state.secure_backup_gate, details),
            ),
            (
                t("sessionStatus.lastChecked"),
                details.map_or_else(unavailable, |d| {
                    SharedString::from(crate::format::moment(d.checked_at_ms))
                }),
            ),
        ];
        let failure = match status {
            CurrentSessionStatusState::Failed { kind, .. } => {
                Some(current_session_failure_text(*kind))
            }
            _ => None,
        };
        let failed = failure.is_some();
        let alerts = runtime_alerts(&state);
        let retrying_secure_backup = self.retrying_secure_backup.is_some()
            || matches!(state.secure_backup_gate, SecureBackupGateState::Checking);
        let device_id = match &state.session {
            SessionState::Ready(info) | SessionState::Locked(info) => info.device_id.clone(),
            _ => String::new(),
        };
        let can_restart = match &state.sync {
            SyncState::Stopped => true,
            // An authentication failure needs a sign-in, not a restart.
            SyncState::Failed { .. } => state.sync.offers_retry(),
            SyncState::Reconnecting { reason } => reason != "sync_failed_auth",
            SyncState::Starting | SyncState::Running => false,
        };
        let manage_url = account_url(&state);
        let has_manage_url = manage_url.is_some();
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
                    .when(!alerts.is_empty(), |this| {
                        let heading = t("sessionStatus.runtimeWarnings");
                        let danger = cx.theme().danger;
                        this.child(
                            v_flex()
                                .id("session-runtime-warnings")
                                .test_support()
                                .w_full()
                                .gap_2()
                                .p_3()
                                .rounded(px(8.))
                                .border_1()
                                .border_color(cx.theme().border)
                                .child(ui::field_name(heading.clone(), cx).test_text(heading))
                                .children(alerts.into_iter().map(|alert| {
                                    v_flex()
                                        .id(alert.id)
                                        .test_support()
                                        .gap_1()
                                        .child(
                                            div()
                                                .text_sm()
                                                .font_weight(FontWeight::SEMIBOLD)
                                                .when(!alert.warning, |d| d.text_color(danger))
                                                .child(alert.title.clone())
                                                .test_text(alert.title),
                                        )
                                        .child(
                                            crate::ui::muted(alert.detail.clone(), cx)
                                                .test_text(alert.detail),
                                        )
                                        .when_some(alert.retry, |col, retry| {
                                            let button = match retry {
                                                AlertRetry::SecureBackup => {
                                                    Button::new("runtime-alert-retry-secure-backup")
                                                        .label(t("gate.secureBackupRetry"))
                                                        .loading(retrying_secure_backup)
                                                        .disabled(retrying_secure_backup)
                                                        .on_click(cx.listener(|this, _, _, cx| {
                                                            this.retry_secure_backup(cx);
                                                        }))
                                                }
                                                AlertRetry::Sync => {
                                                    Button::new("runtime-alert-retry-sync")
                                                        .label(t("sessionStatus.retry"))
                                                        .on_click(cx.listener(|this, _, _, cx| {
                                                            this.restart_sync(cx);
                                                        }))
                                                }
                                            };
                                            col.child(h_flex().child(button.outline().small()))
                                        })
                                })),
                        )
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
                                            this.restart_sync(cx);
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
                    .when(devices.is_empty(), |this| {
                        let text = t("ownSessions.notChecked");
                        this.child(crate::ui::muted(text.clone(), cx).test_text(text))
                    })
                    .when(!devices.is_empty() && others.is_empty(), |this| {
                        let text = t("ownSessions.none");
                        this.child(crate::ui::muted(text.clone(), cx).test_text(text))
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
                    .child({
                        let hint = t(sign_out_hint_id(has_manage_url, can_sign_out));
                        crate::ui::muted(hint.clone(), cx).test_text(hint)
                    }),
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
    baseline_request_id: Option<u64>,
    server_asked_password: bool,
    sent_password: bool,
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
            let am = &store.read(cx).state().account_management;
            if this.is_own_attempt(am) {
                match am {
                    AccountManagementState::Succeeded {
                        operation: AccountManagementOperation::SignOutOtherSessions,
                        ..
                    } => {
                        // The dialog ends with the operation it started.
                        crate::ui::close_dialog(window, cx);
                    }
                    // #2634: the server refused a password-less `/delete_devices`
                    // call with a password challenge; reveal the password field.
                    AccountManagementState::Failed {
                        operation: AccountManagementOperation::SignOutOtherSessions,
                        kind: AuthFailureKind::Forbidden,
                        ..
                    } => {
                        this.server_asked_password = true;
                    }
                    _ => {}
                }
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
            baseline_request_id: None,
            server_asked_password: false,
            sent_password: false,
            _subscriptions: vec![observe, typing],
        }
    }

    fn is_own_attempt(&self, state: &AccountManagementState) -> bool {
        if !self.started {
            return false;
        }
        let Some(request_id) = account_management_request_id(state) else {
            return false;
        };
        self.baseline_request_id.is_none_or(|b| request_id > b)
    }

    fn auth_is_no_password(&self, cx: &App) -> bool {
        matches!(
            self.store
                .read(cx)
                .state()
                .account_management_capabilities
                .sign_out_other_sessions,
            OtherSessionsSignOutCapability::Enabled {
                auth: OtherSessionsSignOutAuth::NoPassword
            }
        )
    }

    fn needs_password(&self, cx: &App) -> bool {
        self.server_asked_password
            || matches!(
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

    fn take_submit_payload(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<(Vec<String>, Option<String>)> {
        let needs_password = self.needs_password(cx);
        let password = needs_password.then(|| ui::take(&self.password, window, cx));
        if password.as_ref().is_some_and(|p| p.is_empty()) {
            return None;
        }
        let device_ids = self.devices.iter().map(|d| d.device_id.clone()).collect();
        Some((device_ids, password))
    }

    fn submit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some((device_ids, password)) = self.take_submit_payload(window, cx) else {
            return;
        };
        self.baseline_request_id =
            account_management_request_id(&self.store.read(cx).state().account_management);
        self.started = true;
        self.sent_password = password.is_some();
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
        let own_attempt = self.is_own_attempt(&state.account_management);
        let working = own_attempt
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
        let auth_is_no_password = self.auth_is_no_password(cx);
        let failed = match &state.account_management {
            AccountManagementState::Failed {
                operation: AccountManagementOperation::SignOutOtherSessions,
                kind,
                ..
            } if own_attempt => Some(sign_out_failure_text(
                *kind,
                auth_is_no_password,
                self.sent_password,
            )),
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
                let label = t("ownSessions.signOutPassword");
                v_flex()
                    .id("sign-out-password-field")
                    .test_support()
                    .gap_1()
                    .child(
                        div()
                            .text_sm()
                            .font_weight(FontWeight::MEDIUM)
                            .child(label.clone())
                            .test_text(label),
                    )
                    .child(div().id("sign-out-password-input").test_support().child(
                        gpui_kit::component::input::Input::new(&self.password).disabled(working),
                    ))
                    .into_any_element()
            } else {
                let text = t("ownSessions.signOutNoPassword");
                crate::ui::muted(text.clone(), cx)
                    .test_text(text)
                    .into_any_element()
            })
            .when_some(failed, |this, text| {
                this.child(crate::ui::problem(text.clone(), cx).test_text(text))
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
    // `gpui_kit` has a `test` of its own.
    use core::prelude::v1::test;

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

    #[core::prelude::v1::test]
    fn every_area_three_session_id_exists_in_all_languages() {
        for id in [
            "ownSessions.notChecked",
            "ownSessions.signOutHint",
            "ownSessions.signOutPasswordRequired",
            "sessionStatus.backupNotReady",
            "sessionStatus.connectionUnavailable",
            "sessionStatus.runtimeAlertSecureBackup",
            "sessionStatus.runtimeWarnings",
        ] {
            crate::i18n::assert_in_every_catalogue(id);
        }
    }

    #[core::prelude::v1::test]
    fn key_backup_value_uses_gate_when_not_operational() {
        let ready = CurrentSessionStatusDetails {
            device_display_name: None,
            device_id: "DEV".into(),
            authentication_method: SessionAuthenticationMethod::Password,
            verification: CurrentDeviceTrustState::Verified,
            is_cross_signed_by_owner: true,
            own_identity_verification: OwnIdentityVerification::Verified,
            key_backup: CurrentSessionBackupState::Ready,
            sync_state: CurrentSessionSyncState::Running,
            checked_at_ms: 0,
        };
        assert_eq!(
            key_backup_value(
                true,
                &SecureBackupGateState::BlockedFailed {
                    failure: koushi_gpui_bridge::state::SecureBackupGateFailureKind::Timeout,
                    detail: None,
                },
                Some(&ready),
            ),
            t("sessionStatus.backupNotReady")
        );
        assert_eq!(
            key_backup_value(true, &SecureBackupGateState::Ready, Some(&ready)),
            t("sessionStatus.backupReady")
        );
        assert_eq!(
            key_backup_value(true, &SecureBackupGateState::Checking, Some(&ready)),
            t("sessionStatus.backupReady")
        );
        assert_eq!(
            key_backup_value(false, &SecureBackupGateState::Inactive, None),
            t("sessionStatus.unavailable")
        );
    }

    #[core::prelude::v1::test]
    fn should_recheck_secure_backup_on_open_matches_focus_recheck_rules() {
        use koushi_gpui_bridge::state::{PendingKeyCountBucket, SecureBackupGateFailureKind};

        assert!(!should_recheck_secure_backup_on_open(
            &SecureBackupGateState::Ready
        ));
        assert!(!should_recheck_secure_backup_on_open(
            &SecureBackupGateState::UploadingExistingKeys {
                pending: PendingKeyCountBucket::Zero,
            }
        ));
        assert!(!should_recheck_secure_backup_on_open(
            &SecureBackupGateState::DegradedRetrying {
                failure: SecureBackupGateFailureKind::Timeout,
                detail: None,
            }
        ));
        assert!(!should_recheck_secure_backup_on_open(
            &SecureBackupGateState::Checking
        ));
        assert!(!should_recheck_secure_backup_on_open(
            &SecureBackupGateState::Inactive
        ));
        assert!(!should_recheck_secure_backup_on_open(
            &SecureBackupGateState::BlockedFailed {
                failure: SecureBackupGateFailureKind::Unauthorized,
                detail: None,
            }
        ));
        assert!(!should_recheck_secure_backup_on_open(
            &SecureBackupGateState::ExistingBackupNeedsRecovery { failure: None }
        ));
        assert!(!should_recheck_secure_backup_on_open(
            &SecureBackupGateState::ExistingBackupNeedsRecovery {
                failure: Some(SecureBackupGateFailureKind::InvalidRecoveryKey),
            }
        ));
        assert!(should_recheck_secure_backup_on_open(
            &SecureBackupGateState::BlockedFailed {
                failure: SecureBackupGateFailureKind::Timeout,
                detail: None,
            }
        ));
    }

    #[core::prelude::v1::test]
    fn sign_out_hint_prefers_server_then_koushi_then_other_client() {
        assert_eq!(sign_out_hint_id(true, false), "ownSessions.signOutHint");
        assert_eq!(sign_out_hint_id(true, true), "ownSessions.signOutHint");
        assert_eq!(
            sign_out_hint_id(false, true),
            "ownSessions.signOutHintInKoushi"
        );
        assert_eq!(
            sign_out_hint_id(false, false),
            "ownSessions.signOutHintOtherClient"
        );
    }

    #[core::prelude::v1::test]
    fn sign_out_failure_text_asks_for_password_only_before_password_is_sent() {
        assert_eq!(
            sign_out_failure_text(AuthFailureKind::Forbidden, true, false),
            t("ownSessions.signOutPasswordRequired")
        );
        assert_eq!(
            sign_out_failure_text(AuthFailureKind::Forbidden, true, true),
            t("ownSessions.signOutWrongPassword")
        );
        assert_eq!(
            sign_out_failure_text(AuthFailureKind::Forbidden, false, false),
            t("ownSessions.signOutWrongPassword")
        );
    }

    #[core::prelude::v1::test]
    fn runtime_alerts_include_secure_backup_sync_and_connectivity_session_failure() {
        let mut state = AppState::default();
        state.session = SessionState::Ready(koushi_gpui_bridge::state::SessionInfo {
            homeserver: "https://example.invalid".into(),
            user_id: "@member:example.invalid".into(),
            device_id: "DEV".into(),
            authentication_method: SessionAuthenticationMethod::Password,
        });
        state.secure_backup_gate = SecureBackupGateState::DegradedRetrying {
            failure: koushi_gpui_bridge::state::SecureBackupGateFailureKind::Network,
            detail: None,
        };
        state.sync = SyncState::Reconnecting {
            reason: "network_offline".into(),
        };
        state.current_session_status = CurrentSessionStatusState::Failed {
            request_id: 7,
            kind: CurrentSessionStatusFailureKind::TimedOut,
            checked_at_ms: 0,
            last_known_details: None,
            consecutive_failures: 1,
        };

        let alerts = runtime_alerts(&state);
        assert_eq!(alerts.len(), 3);
        assert_eq!(alerts[0].title, t("sessionStatus.runtimeAlertSecureBackup"));
        assert_eq!(alerts[0].retry, Some(AlertRetry::SecureBackup));
        assert_eq!(alerts[1].title, t("sessionStatus.sync"));
        assert_eq!(alerts[1].retry, None, "heals by itself");
        assert_eq!(alerts[2].title, t("sessionStatus.connectionUnavailable"));
        assert_eq!(alerts[2].detail, t("sessionStatus.failureTimedOut"));

        state.current_session_status = CurrentSessionStatusState::Failed {
            request_id: 8,
            kind: CurrentSessionStatusFailureKind::Server,
            checked_at_ms: 0,
            last_known_details: None,
            consecutive_failures: 1,
        };
        let alerts = runtime_alerts(&state);
        assert_eq!(alerts[2].title, t("sessionStatus.failed"));
    }

    #[core::prelude::v1::test]
    fn checking_gate_produces_no_backup_runtime_alert_on_healthy_session() {
        let mut state = AppState::default();
        state.session = SessionState::Ready(koushi_gpui_bridge::state::SessionInfo {
            homeserver: "https://example.invalid".into(),
            user_id: "@member:example.invalid".into(),
            device_id: "DEV".into(),
            authentication_method: SessionAuthenticationMethod::Password,
        });
        state.secure_backup_gate = SecureBackupGateState::Checking;
        assert!(runtime_alerts(&state).is_empty());
    }

    #[gpui::test]
    fn sign_out_dialog_requires_and_carries_password_after_forbidden(cx: &mut TestAppContext) {
        use std::sync::Arc;

        use koushi_gpui_bridge::{Bridge, BridgeMsg, state::SessionInfo};

        let mut state = AppState::default();
        state.session = SessionState::Ready(SessionInfo {
            homeserver: "https://example.invalid".into(),
            user_id: "@member:example.invalid".into(),
            device_id: "CURRENT".into(),
            authentication_method: SessionAuthenticationMethod::Sso,
        });
        state
            .account_management_capabilities
            .sign_out_other_sessions = OtherSessionsSignOutCapability::Enabled {
            auth: OtherSessionsSignOutAuth::NoPassword,
        };
        let target = device("OTHER1", DeviceTrustLevel::Unverified, false);

        cx.update(gpui_kit::init);
        cx.executor().allow_parking();
        let dir =
            std::env::temp_dir().join(format!("koushi-gpui-signout-unit-{}", std::process::id()));
        let (bridge, rx) = Bridge::start(dir).unwrap();
        drop(rx);
        let (tx, msgs) = futures::channel::mpsc::unbounded();
        tx.unbounded_send(BridgeMsg::State(Arc::new(state.clone())))
            .unwrap();
        let store = cx.new(|cx| Store::new(bridge, msgs, cx));
        let (dialog, cx) = cx.add_window_view(|window, cx| {
            SignOutDialog::new(store.clone(), vec![target], window, cx)
        });
        cx.run_until_parked();

        let initial =
            cx.update(|window, cx| dialog.update(cx, |d, cx| d.take_submit_payload(window, cx)));
        assert_eq!(initial, Some((vec!["OTHER1".to_string()], None)));

        cx.update(|window, cx| dialog.update(cx, |d, cx| d.submit(window, cx)));
        cx.run_until_parked();

        state.account_management = AccountManagementState::Failed {
            request_id: 10,
            operation: AccountManagementOperation::SignOutOtherSessions,
            kind: AuthFailureKind::Forbidden,
        };
        tx.unbounded_send(BridgeMsg::State(Arc::new(state)))
            .unwrap();
        cx.run_until_parked();

        dialog.read_with(cx, |d, cx| {
            assert!(d.server_asked_password);
            assert!(d.needs_password(cx));
        });

        let empty_retry =
            cx.update(|window, cx| dialog.update(cx, |d, cx| d.take_submit_payload(window, cx)));
        assert_eq!(empty_retry, None, "empty password must not be submitted");

        cx.update(|window, cx| {
            let input = dialog.read(cx).password.clone();
            input.update(cx, |input, cx| {
                input.set_value("synthetic-retry-password", window, cx)
            });
        });
        let retry_payload =
            cx.update(|window, cx| dialog.update(cx, |d, cx| d.take_submit_payload(window, cx)));
        assert_eq!(
            retry_payload,
            Some((
                vec!["OTHER1".to_string()],
                Some("synthetic-retry-password".to_string()),
            ))
        );
        dialog.read_with(cx, |d, cx| {
            assert!(d.password.read(cx).value().is_empty());
        });

        cx.update(|window, cx| {
            let input = dialog.read(cx).password.clone();
            input.update(cx, |input, cx| {
                input.set_value("synthetic-retry-password", window, cx)
            });
            dialog.update(cx, |d, cx| d.submit(window, cx));
        });
        dialog.read_with(cx, |d, cx| {
            assert!(d.sent_password);
            assert!(d.password.read(cx).value().is_empty());
        });
    }
}
