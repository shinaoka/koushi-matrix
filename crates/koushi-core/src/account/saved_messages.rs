//! `saved_messages` ownership for `AccountActor` (#60).
//!
//! Reads and writes personal bookmarks in Matrix private global `account_data`
//! (`app.koushi.saved_messages`) through `koushi-sdk`. Every save/unsave runs
//! read-modify-write against the homeserver so out-of-band changes from other
//! devices are preserved and reconciled cleanly.

use koushi_protocol::command::SavedMessagesRequest;
use koushi_protocol::event::{AccountEvent, CoreEvent};
use koushi_protocol::failure::CoreFailure;
use koushi_protocol::ids::{AccountKey, RequestId};
use koushi_state::{AppAction, SavedMessagesFailureKind, SavedMessagesOperation};

use super::actor::AccountActor;

impl AccountActor {
    pub(super) async fn handle_saved_messages(
        &self,
        request_id: RequestId,
        request: SavedMessagesRequest,
    ) {
        match request {
            SavedMessagesRequest::List => self.handle_saved_messages_list(request_id).await,
            SavedMessagesRequest::Save { room_id, event_id } => {
                self.handle_saved_message_save(request_id, room_id, event_id)
                    .await;
            }
            SavedMessagesRequest::Unsave { room_id, event_id } => {
                self.handle_saved_message_unsave(request_id, room_id, event_id)
                    .await;
            }
        }
    }

    async fn handle_saved_messages_list(&self, request_id: RequestId) {
        let Some(session) = &self.session else {
            self.send_actions(vec![AppAction::SavedMessagesLoadFailed {
                request_id: request_id.sequence,
                failure_kind: SavedMessagesFailureKind::SessionRequired,
            }])
            .await;
            self.emit_failure(request_id, CoreFailure::SessionRequired);
            return;
        };

        match koushi_sdk::get_saved_messages(session).await {
            Ok(data) => {
                let items = data.items;
                self.send_actions(vec![AppAction::SavedMessagesLoaded {
                    request_id: request_id.sequence,
                    items: items.clone(),
                }])
                .await;
                self.emit(CoreEvent::Account(AccountEvent::SavedMessagesUpdated {
                    request_id,
                    account_key: AccountKey(session.info.user_id.clone()),
                    items,
                }));
            }
            Err(failure_kind) => {
                self.send_actions(vec![AppAction::SavedMessagesLoadFailed {
                    request_id: request_id.sequence,
                    failure_kind,
                }])
                .await;
                self.emit_failure(
                    request_id,
                    CoreFailure::SavedMessagesOperationFailed { kind: failure_kind },
                );
            }
        }
    }

    async fn handle_saved_message_save(
        &self,
        request_id: RequestId,
        room_id: String,
        event_id: String,
    ) {
        let Some(session) = &self.session else {
            self.send_actions(vec![AppAction::SavedMessageOperationFailed {
                request_id: request_id.sequence,
                operation: SavedMessagesOperation::Save,
                failure_kind: SavedMessagesFailureKind::SessionRequired,
                items: None,
            }])
            .await;
            self.emit_failure(request_id, CoreFailure::SessionRequired);
            return;
        };

        let ts = crate::time::current_epoch_ms();
        match koushi_sdk::save_message(session, &room_id, &event_id, ts).await {
            Ok(data) => {
                let items = data.items;
                self.send_actions(vec![AppAction::SavedMessageOperationSucceeded {
                    request_id: request_id.sequence,
                    operation: SavedMessagesOperation::Save,
                    items: items.clone(),
                }])
                .await;
                self.emit(CoreEvent::Account(AccountEvent::SavedMessagesUpdated {
                    request_id,
                    account_key: AccountKey(session.info.user_id.clone()),
                    items,
                }));
            }
            Err((failure_kind, reconciled_items)) => {
                self.send_actions(vec![AppAction::SavedMessageOperationFailed {
                    request_id: request_id.sequence,
                    operation: SavedMessagesOperation::Save,
                    failure_kind,
                    items: reconciled_items,
                }])
                .await;
                self.emit_failure(
                    request_id,
                    CoreFailure::SavedMessagesOperationFailed { kind: failure_kind },
                );
            }
        }
    }

    async fn handle_saved_message_unsave(
        &self,
        request_id: RequestId,
        room_id: String,
        event_id: String,
    ) {
        let Some(session) = &self.session else {
            self.send_actions(vec![AppAction::SavedMessageOperationFailed {
                request_id: request_id.sequence,
                operation: SavedMessagesOperation::Unsave,
                failure_kind: SavedMessagesFailureKind::SessionRequired,
                items: None,
            }])
            .await;
            self.emit_failure(request_id, CoreFailure::SessionRequired);
            return;
        };

        match koushi_sdk::unsave_message(session, &room_id, &event_id).await {
            Ok(data) => {
                let items = data.items;
                self.send_actions(vec![AppAction::SavedMessageOperationSucceeded {
                    request_id: request_id.sequence,
                    operation: SavedMessagesOperation::Unsave,
                    items: items.clone(),
                }])
                .await;
                self.emit(CoreEvent::Account(AccountEvent::SavedMessagesUpdated {
                    request_id,
                    account_key: AccountKey(session.info.user_id.clone()),
                    items,
                }));
            }
            Err((failure_kind, reconciled_items)) => {
                self.send_actions(vec![AppAction::SavedMessageOperationFailed {
                    request_id: request_id.sequence,
                    operation: SavedMessagesOperation::Unsave,
                    failure_kind,
                    items: reconciled_items,
                }])
                .await;
                self.emit_failure(
                    request_id,
                    CoreFailure::SavedMessagesOperationFailed { kind: failure_kind },
                );
            }
        }
    }
}
