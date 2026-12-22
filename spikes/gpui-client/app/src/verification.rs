//! Emoji (SAS) verification as a dialog that opens by itself when Core
//! reports a verification in progress, whoever started it. Core owns the flow;
//! this only shows its state and sends accept, confirm and cancel.

use gpui_kit::{
    component::{
        ActiveTheme as _, WindowExt as _,
        button::{Button, ButtonVariants as _},
        dialog::DialogId,
        h_flex, v_flex,
    },
    prelude::FluentBuilder as _,
    *,
};
use koushi_gpui_bridge::{
    protocol::{AccountCommand, CoreCommand},
    state::{
        SasEmoji, TrustOperationFailureKind, VerificationCancelReason, VerificationFlowState,
        VerificationInitiator, VerificationTarget,
    },
};

use crate::{i18n::t, settings::ui, store::Store};

/// What the dialog shows for a flow state.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Step {
    /// The other side asked; waiting for the user to accept.
    Incoming(VerificationTarget),
    /// We asked; waiting for the other side.
    Waiting(VerificationTarget),
    /// Both sides agreed; Core is starting the comparison.
    Starting,
    Compare(Vec<SasEmoji>),
    Confirming,
    Done,
    Failed(TrustOperationFailureKind),
}

pub(crate) fn step_of(flow: &VerificationFlowState) -> Option<(u64, Step)> {
    Some(match flow {
        VerificationFlowState::Idle => return None,
        VerificationFlowState::Requested {
            request_id,
            target,
            initiator,
        } => (
            *request_id,
            match initiator {
                VerificationInitiator::Them => Step::Incoming(target.clone()),
                VerificationInitiator::Us => Step::Waiting(target.clone()),
            },
        ),
        VerificationFlowState::Accepted { request_id, .. } => (*request_id, Step::Starting),
        VerificationFlowState::SasPresented {
            request_id, emojis, ..
        } => (*request_id, Step::Compare(emojis.clone())),
        VerificationFlowState::Confirming { request_id, .. } => (*request_id, Step::Confirming),
        VerificationFlowState::Done { request_id, .. } => (*request_id, Step::Done),
        VerificationFlowState::Failed {
            request_id, kind, ..
        } => (*request_id, Step::Failed(*kind)),
    })
}

/// Whether a new dialog should open: a flow is in progress that the user has
/// not already closed, and none is showing.
pub(crate) fn should_open(
    flow: &VerificationFlowState,
    dismissed: Option<u64>,
    showing: bool,
) -> bool {
    !showing && flow.is_in_progress() && step_of(flow).is_some_and(|(id, _)| Some(id) != dismissed)
}

struct WatcherHandle(Entity<Watcher>);
impl Global for WatcherHandle {}

struct Watcher {
    store: Entity<Store>,
    showing: Option<DialogId>,
    dismissed: Option<u64>,
    _observe: Subscription,
}

/// Starts watching Core for verifications. Call once, with the main window.
pub fn init(store: Entity<Store>, window: &mut Window, cx: &mut App) {
    let watcher = cx.new(|cx| {
        let observe = cx.observe_in(&store, window, |this: &mut Watcher, _, window, cx| {
            this.check(window, cx)
        });
        Watcher {
            store: store.clone(),
            showing: None,
            dismissed: None,
            _observe: observe,
        }
    });
    watcher.update(cx, |this, cx| this.check(window, cx));
    cx.set_global(WatcherHandle(watcher));
}

impl Watcher {
    fn check(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let flow = self.store.read(cx).state().e2ee_trust.verification.clone();
        if let Some(id) = self.showing {
            if matches!(flow, VerificationFlowState::Idle) {
                window.close_dialog_by_id(id, cx);
                self.showing = None;
            }
            return;
        }
        if !should_open(&flow, self.dismissed, false) {
            return;
        }
        let store = self.store.clone();
        let view = cx.new(|cx| VerificationDialog::new(store, cx));
        let content = view.clone();
        let id = window.open_dialog(cx, move |dialog, _, _| {
            dialog
                .title(t("trust.verification"))
                .w(px(440.))
                .close_button(false)
                .overlay_closable(false)
                .keyboard(false)
                .footer(div())
                .child(content.clone())
        });
        self.showing = Some(id);
    }

    fn closed(&mut self, request_id: Option<u64>) {
        self.showing = None;
        if request_id.is_some() {
            self.dismissed = request_id;
        }
    }
}

struct VerificationDialog {
    store: Entity<Store>,
    /// The flow this dialog was opened for; kept while it is showing a result.
    last: Option<(u64, Step)>,
    _observe: Subscription,
}

impl VerificationDialog {
    fn new(store: Entity<Store>, cx: &mut Context<Self>) -> Self {
        let last = step_of(&store.read(cx).state().e2ee_trust.verification);
        let observe = cx.observe(&store, |this, store, cx| {
            // Keep the last step once Core clears the flow, so a result stays
            // readable until the user closes the dialog.
            if let Some(step) = step_of(&store.read(cx).state().e2ee_trust.verification) {
                this.last = Some(step);
            }
            cx.notify();
        });
        Self {
            store,
            last,
            _observe: observe,
        }
    }

    fn send(
        &self,
        cx: &mut Context<Self>,
        build: impl FnOnce(koushi_gpui_bridge::protocol::RequestId) -> AccountCommand,
    ) {
        ui::send(&self.store, cx, t("trust.verification"), |request_id| {
            CoreCommand::Account(build(request_id))
        });
    }

    fn accept(&mut self, flow_id: u64, cx: &mut Context<Self>) {
        self.send(cx, |request_id| AccountCommand::AcceptVerification {
            request_id,
            flow_id,
        });
    }

    fn confirm(&mut self, flow_id: u64, cx: &mut Context<Self>) {
        self.send(cx, |request_id| AccountCommand::ConfirmSasVerification {
            request_id,
            flow_id,
        });
    }

    fn cancel(&mut self, flow_id: u64, reason: VerificationCancelReason, cx: &mut Context<Self>) {
        self.send(cx, |request_id| AccountCommand::CancelVerification {
            request_id,
            flow_id,
            reason,
        });
    }

    /// Closes the dialog; a flow still running is cancelled first.
    fn close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let running = self
            .store
            .read(cx)
            .state()
            .e2ee_trust
            .verification
            .is_in_progress();
        let id = self.last.as_ref().map(|(id, _)| *id);
        if let (true, Some(flow_id)) = (running, id) {
            self.cancel(flow_id, VerificationCancelReason::User, cx);
        }
        window.close_dialog(cx);
        if cx.has_global::<WatcherHandle>() {
            let watcher = cx.global::<WatcherHandle>().0.clone();
            watcher.update(cx, |w, _| w.closed(id));
        }
    }
}

impl Render for VerificationDialog {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some((flow_id, step)) = self.last.clone() else {
            return v_flex().into_any_element();
        };
        let line = |id: &'static str, cx: &App| {
            div()
                .text_sm()
                .child(t(id))
                .text_color(cx.theme().foreground)
        };
        let close = |cx: &mut Context<Self>, label: &'static str, id: &'static str| {
            Button::new(id)
                .outline()
                .label(t(label))
                .on_click(cx.listener(|this, _, window, cx| this.close(window, cx)))
        };
        let (body, buttons): (Div, Div) = match step {
            Step::Incoming(target) => (
                v_flex()
                    .gap_2()
                    .child(line("people.security.verifyIncoming", cx))
                    .child(crate::ui::muted(
                        format!("{} · {}", target.user_id, target.device_id),
                        cx,
                    )),
                h_flex()
                    .gap_2()
                    .justify_end()
                    .child(close(
                        cx,
                        "trust.declineVerification",
                        "verification-decline",
                    ))
                    .child(
                        Button::new("verification-accept")
                            .primary()
                            .label(t("trust.acceptVerification"))
                            .on_click(cx.listener(move |this, _, _, cx| this.accept(flow_id, cx))),
                    ),
            ),
            Step::Waiting(_) => (
                v_flex()
                    .gap_2()
                    .child(line("people.security.verifyWaiting", cx)),
                h_flex()
                    .justify_end()
                    .child(close(cx, "action.cancel", "verification-cancel")),
            ),
            Step::Starting => (
                v_flex()
                    .gap_2()
                    .child(line("people.security.verifyStarting", cx)),
                h_flex()
                    .justify_end()
                    .child(close(cx, "action.cancel", "verification-cancel")),
            ),
            Step::Compare(emojis) => (
                v_flex()
                    .gap_3()
                    .child(line("people.security.verifyCompare", cx))
                    .child(h_flex().flex_wrap().gap_3().justify_center().children(
                        emojis.into_iter().enumerate().map(|(i, e)| {
                            v_flex()
                                .id(("sas-emoji", i))
                                .items_center()
                                .w(rems(4.5))
                                .child(div().text_2xl().child(e.symbol))
                                .child(
                                    div()
                                        .text_xs()
                                        .text_center()
                                        .text_color(cx.theme().muted_foreground)
                                        .child(e.description),
                                )
                        }),
                    )),
                h_flex()
                    .gap_2()
                    .justify_end()
                    .child(
                        Button::new("verification-mismatch")
                            .danger()
                            .label(t("people.security.verifyNoMatch"))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.cancel(flow_id, VerificationCancelReason::Mismatch, cx)
                            })),
                    )
                    .child(
                        Button::new("verification-match")
                            .primary()
                            .label(t("people.security.verifyMatch"))
                            .on_click(cx.listener(move |this, _, _, cx| this.confirm(flow_id, cx))),
                    ),
            ),
            Step::Confirming => (
                v_flex()
                    .gap_2()
                    .child(line("people.security.verifyConfirming", cx)),
                h_flex()
                    .justify_end()
                    .child(close(cx, "action.cancel", "verification-cancel")),
            ),
            Step::Done => (
                v_flex()
                    .gap_2()
                    .child(line("people.security.verifyDone", cx)),
                h_flex().justify_end().child(close(
                    cx,
                    "trust.closeVerification",
                    "verification-close",
                )),
            ),
            Step::Failed(kind) => {
                (
                    v_flex()
                        .gap_2()
                        .child(div().text_sm().text_color(cx.theme().danger).child(t(
                            match kind {
                                TrustOperationFailureKind::Cancelled => {
                                    "people.security.verifyFailedCancelled"
                                }
                                TrustOperationFailureKind::Mismatch => {
                                    "people.security.verifyFailedMismatch"
                                }
                                TrustOperationFailureKind::Timeout => {
                                    "people.security.verifyFailedTimeout"
                                }
                                _ => "people.security.verifyFailedOther",
                            },
                        ))),
                    h_flex().justify_end().child(close(
                        cx,
                        "trust.closeVerification",
                        "verification-close",
                    )),
                )
            }
        };
        v_flex()
            .gap_4()
            .child(body)
            .child(buttons)
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn target() -> VerificationTarget {
        VerificationTarget {
            user_id: "@a:b".into(),
            device_id: "D".into(),
        }
    }

    #[core::prelude::v1::test]
    fn a_request_from_them_waits_for_the_user_and_one_from_us_for_them() {
        let them = VerificationFlowState::Requested {
            request_id: 1,
            target: target(),
            initiator: VerificationInitiator::Them,
        };
        let us = VerificationFlowState::Requested {
            request_id: 2,
            target: target(),
            initiator: VerificationInitiator::Us,
        };
        assert_eq!(step_of(&them), Some((1, Step::Incoming(target()))));
        assert_eq!(step_of(&us), Some((2, Step::Waiting(target()))));
        assert_eq!(step_of(&VerificationFlowState::Idle), None);
    }

    #[core::prelude::v1::test]
    fn a_dialog_opens_only_for_a_running_flow_that_was_not_closed() {
        let flow = VerificationFlowState::Requested {
            request_id: 7,
            target: target(),
            initiator: VerificationInitiator::Them,
        };
        assert!(should_open(&flow, None, false));
        assert!(!should_open(&flow, Some(7), false));
        assert!(should_open(&flow, Some(6), false));
        assert!(!should_open(&flow, None, true));
        let done = VerificationFlowState::Done {
            request_id: 7,
            target: target(),
        };
        assert!(!should_open(&done, None, false));
    }
}
