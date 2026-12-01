//! Space rail reorder: plan `m.space_order` writes from the reducer-owned
//! Space list, show them as echoes, and hand them to RoomActor to write.
//! State-machine canon, "Space rail order".

use super::AppActor;
use koushi_diagnostics::{DiagnosticEvent, DiagnosticField, DiagnosticLevel, record};
use koushi_protocol::ids::RequestId;
use koushi_state::{AppAction, plan_space_order_writes};

impl AppActor {
    /// Returns whether state changed.
    pub(super) async fn reorder_spaces(
        &mut self,
        request_id: RequestId,
        space_ids: Vec<String>,
    ) -> bool {
        let Some(writes) = plan_space_order_writes(&self.state.spaces, &space_ids) else {
            record_reorder("rejected", 0);
            return false;
        };
        if writes.is_empty() {
            record_reorder("unchanged", 0);
            return false;
        }
        let effects = self
            .reduce_app_action(AppAction::SpaceOrderWritesRequested {
                writes: writes.clone(),
            })
            .await;
        if effects.is_empty() {
            record_reorder("rejected", 0);
            return false;
        }
        self.handle_ui_event_effects(&effects).await;
        record_reorder("planned", writes.len());

        let forwarded = self
            .account_actor
            .send(crate::account::AccountMessage::WriteSpaceOrders {
                request_id,
                writes: writes.clone(),
            })
            .await;
        if !forwarded {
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
        true
    }
}

fn record_reorder(outcome: &'static str, write_count: usize) {
    record(
        DiagnosticEvent::new(DiagnosticLevel::Debug, "core.space_order", "reorder")
            .field(DiagnosticField::token("outcome", outcome))
            .field(DiagnosticField::count("write_count", write_count as u64)),
    );
}
