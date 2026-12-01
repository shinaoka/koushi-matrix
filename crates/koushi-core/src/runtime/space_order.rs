//! Space rail order: the reducer plans `m.space_order` writes and shows them
//! as echoes; AppActor hands the writes to RoomActor. State-machine canon,
//! "Space rail order".

use super::AppActor;
use koushi_diagnostics::{DiagnosticEvent, DiagnosticField, DiagnosticLevel, record};
use koushi_protocol::ids::RequestId;
use koushi_state::{AppAction, AppEffect, SpaceOrderWrite};

impl AppActor {
    /// Returns whether state changed.
    pub(super) async fn reorder_spaces(
        &mut self,
        request_id: RequestId,
        space_ids: Vec<String>,
    ) -> bool {
        let effects = self
            .reduce_app_action(AppAction::ReorderSpaces { space_ids })
            .await;
        let (writes, effects): (Vec<_>, Vec<_>) = effects
            .into_iter()
            .partition(|effect| matches!(effect, AppEffect::WriteSpaceOrders { .. }));
        let changed = !effects.is_empty();
        self.handle_ui_event_effects(&effects).await;
        record_reorder(if changed {
            "planned"
        } else {
            "rejected_or_unchanged"
        });
        for effect in writes {
            if let AppEffect::WriteSpaceOrders { writes } = effect {
                self.forward_space_order_writes(request_id, writes).await;
            }
        }
        changed
    }

    /// Hands planned writes to RoomActor; if the account actor is gone, every
    /// write fails so its echo ends.
    pub(super) async fn forward_space_order_writes(
        &mut self,
        request_id: RequestId,
        writes: Vec<SpaceOrderWrite>,
    ) {
        let forwarded = self
            .account_actor
            .send(crate::account::AccountMessage::WriteSpaceOrders {
                request_id,
                writes: writes.clone(),
            })
            .await;
        if forwarded {
            return;
        }
        for write in writes {
            let effects = self
                .reduce_app_action(AppAction::SpaceOrderWriteFailed {
                    space_id: write.space_id,
                    order: write.order,
                })
                .await;
            self.handle_ui_event_effects(&effects).await;
        }
    }
}

fn record_reorder(outcome: &'static str) {
    record(
        DiagnosticEvent::new(DiagnosticLevel::Debug, "core.space_order", "reorder")
            .field(DiagnosticField::token("outcome", outcome)),
    );
}
