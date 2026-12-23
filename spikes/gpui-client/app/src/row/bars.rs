//! Timeline chrome that is not a message: the gap in the history and the bar
//! for messages that were not sent.

use gpui_kit::{
    component::{ActiveTheme as _, h_flex},
    *,
};
use koushi_gpui_bridge::{
    protocol::{
        AppCommand, CoreCommand, TimelineCommand, TimelineKey, TimelinePendingSendTransaction,
        TimelineSendState,
    },
    state::TimelineContinuityState,
};

use super::controls;
use crate::{i18n::t, store::Store};

/// Whether Core gave up repairing the history; until then it is repairing.
pub(crate) fn repair_failed(continuity: &TimelineContinuityState) -> bool {
    matches!(continuity, TimelineContinuityState::FailedIncomplete { .. })
}

/// `.timeline-gap-row`: where messages are missing, and Retry once repair failed.
pub(crate) fn gap(
    id: String,
    failed: bool,
    store: &Entity<Store>,
    room_id: String,
    cx: &App,
) -> AnyElement {
    let theme = cx.theme();
    let retry = failed.then(|| {
        let store = store.clone();
        controls::action(
            format!("{id}:retry"),
            "refresh-cw",
            t("gate.retry"),
            false,
            cx,
        )
        .debug_selector(|| "gap-retry".to_owned())
        .on_click(move |_, _, cx| {
            let room_id = room_id.clone();
            store.update(cx, |store, _| {
                let request = store.bridge().send(|request_id| {
                    CoreCommand::App(AppCommand::RepairRoomTimeline {
                        request_id,
                        room_id,
                    })
                });
                store.watch(request, "repair the history");
            });
        })
    });
    h_flex()
        .id(SharedString::from(id))
        .debug_selector(|| "timeline-gap".to_owned())
        .w_full()
        .my(px(8.))
        .px(px(14.))
        .py(px(10.))
        .gap(px(12.))
        .flex_wrap()
        .items_center()
        .justify_center()
        .border_1()
        .border_dashed()
        .border_color(if failed { theme.danger } else { theme.border })
        .rounded(px(8.))
        .bg(theme.muted.opacity(0.4))
        .text_size(px(13.))
        .text_color(theme.muted_foreground)
        .child(div().min_w_0().child(t(if failed {
            "timeline.gapRepairFailed"
        } else {
            "timeline.gapRepairing"
        })))
        .children(retry)
        .into_any_element()
}

/// Transactions the bar acts on, in Core's order (the order they were sent):
/// not sent, or waiting while the room cannot be written to.
pub(crate) fn unsent(pending: &[TimelinePendingSendTransaction], can_write: bool) -> Vec<String> {
    pending
        .iter()
        .filter(|txn| match txn.send_state {
            TimelineSendState::NotSent { .. } => true,
            TimelineSendState::Sending => !can_write,
            _ => false,
        })
        .map(|txn| txn.transaction_id.clone())
        .collect()
}

/// What the bar's two buttons do to every listed transaction.
pub(crate) fn send_all(
    store: &Entity<Store>,
    key: &TimelineKey,
    transactions: &[String],
    resend: bool,
    cx: &mut App,
) {
    store.update(cx, |store, _| {
        for transaction_id in transactions {
            let (key, transaction_id) = (key.clone(), transaction_id.clone());
            let request = store.bridge().send(|request_id| {
                CoreCommand::Timeline(if resend {
                    TimelineCommand::RetrySend {
                        request_id,
                        key,
                        transaction_id,
                    }
                } else {
                    TimelineCommand::CancelSend {
                        request_id,
                        key,
                        transaction_id,
                    }
                })
            });
            store.watch(
                request,
                if resend {
                    "retry sending"
                } else {
                    "cancel sending"
                },
            );
        }
    });
}

/// `.timeline-send-bar`: docked over the bottom of the timeline, so the reader's
/// position does not change when it comes or goes.
pub(crate) fn unsent_bar(
    transactions: Vec<String>,
    can_write: bool,
    store: Entity<Store>,
    key: TimelineKey,
    cx: &App,
) -> AnyElement {
    let theme = cx.theme();
    let (resend_store, resend_key, resend_txns) =
        (store.clone(), key.clone(), transactions.clone());
    let resend = can_write.then(|| {
        controls::action(
            "unsent-resend-all".to_owned(),
            "refresh-cw",
            t("timeline.resendAll"),
            false,
            cx,
        )
        .debug_selector(|| "resend-all".to_owned())
        .on_click(move |_, _, cx| send_all(&resend_store, &resend_key, &resend_txns, true, cx))
    });
    let cancel = controls::action(
        "unsent-cancel-all".to_owned(),
        "trash",
        t("timeline.cancelAll"),
        true,
        cx,
    )
    .debug_selector(|| "cancel-all".to_owned())
    .on_click(move |_, _, cx| send_all(&store, &key, &transactions, false, cx));
    h_flex()
        .debug_selector(|| "unsent-bar".to_owned())
        .absolute()
        .bottom(px(8.))
        .left(px(16.))
        .right(px(16.))
        .min_h(px(38.))
        .px(px(10.))
        .py(px(7.))
        .gap(px(8.))
        .flex_wrap()
        .items_center()
        .justify_between()
        .border_1()
        .border_color(theme.border)
        .bg(theme.background)
        .text_size(px(13.))
        .font_weight(FontWeight::BOLD)
        .text_color(theme.foreground)
        .occlude()
        .child(div().min_w_0().child(t("timeline.unsentBar")))
        .child(controls::row().mt_0().children(resend).child(cancel))
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn txn(id: &str, state: TimelineSendState) -> TimelinePendingSendTransaction {
        TimelinePendingSendTransaction {
            transaction_id: id.into(),
            send_state: state,
        }
    }

    #[core::prelude::v1::test]
    fn the_bar_lists_every_unsent_transaction_in_core_order() {
        use koushi_gpui_bridge::protocol::TimelineSendFailureReason::Recoverable;
        let pending = [
            txn(
                "b",
                TimelineSendState::NotSent {
                    reason: Recoverable,
                },
            ),
            txn("a", TimelineSendState::Sending),
            txn(
                "c",
                TimelineSendState::NotSent {
                    reason: Recoverable,
                },
            ),
        ];
        assert_eq!(unsent(&pending, true), ["b", "c"]);
        // Sending is waiting, not going, while the room cannot be written to.
        assert_eq!(unsent(&pending, false), ["b", "a", "c"]);
    }
}
